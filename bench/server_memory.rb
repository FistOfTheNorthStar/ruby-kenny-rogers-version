# Peak memory and requests served by a Kenny-compiled server on different numbers of cores,
# for settings given as environment variables (the README's Roadmap: memory on many cores).
#
#   ruby bench/server_memory.rb [options] [VARIANT ...]
#
# A VARIANT is `NAME:KEY=VALUE,KEY=VALUE` (or just `KEY=VALUE,...`): the server's environment
# for that variant. `BIN=/path/to/binary` runs another build of the same app (say, main's).
# A variant named `baseline`, with nothing set, always runs first.
#
#   ruby bench/server_memory.rb scale2:KENNY_GC_YOUNG_SCALE=2 system:KENNY_MALLOC=system
#   ruby bench/server_memory.rb --binary ./blog8 main:BIN=/tmp/blog8-main
#
# Every round starts each variant once on each number of cores (KENNY_THREADS), a new process
# each time, in an order that rotates from round to round: throughput on a desktop varies by
# 10-15% between batches, so variants are only comparable within a round. A run loads the
# paths one after another with `ab -k`, samples the server's resident memory (`ps -o rss`)
# every 0.1 s, and stops the server with SIGTERM. Reported: the median over the rounds of each
# run's peak RSS and requests per second, and their range.
#
# The app (default examples/blog8) needs its gems, databases and assets first:
#   cd examples/blog8 && bundle install && RAILS_ENV=production SECRET_KEY_BASE=x bin/rails db:prepare assets:precompile
# It is copied to a temporary directory and built and run there, so its databases and logs
# stay as they are. Kenny builds against the Ruby that runs this script unless KENNY_RUBY is set.
require "optparse"
require "fileutils"
require "tmpdir"
require "net/http"
require "rbconfig"
require "socket"

# (a sleeping Mac stretches a run to minutes)
if RUBY_PLATFORM.include?("darwin") && !ENV["KENNY_BENCH_AWAKE"] && system("command -v caffeinate >/dev/null 2>&1")
  ENV["KENNY_BENCH_AWAKE"] = "1"
  exec("caffeinate", "-i", RbConfig.ruby, __FILE__, *ARGV)
end

ROOT = File.expand_path("..", __dir__)
opts = { app: File.join(ROOT, "examples/blog8"), entry: "config.ru", binary: nil, threads: [1, 12], requests: 40_000, rounds: 5,
         concurrency: 32, paths: ["/posts", "/posts/2"], port: 47_400, keep: false }
parser = OptionParser.new do |o|
  o.banner = "usage: ruby bench/server_memory.rb [options] [NAME:KEY=VALUE,... ...]"
  o.on("--app DIR", "the app to build and serve (examples/blog8)") { |v| opts[:app] = File.expand_path(v) }
  o.on("--entry FILE", "what `kenny build` compiles, inside the app (config.ru)") { |v| opts[:entry] = v }
  o.on("--binary PATH", "a binary of the app built earlier, instead of building one") { |v| opts[:binary] = File.expand_path(v) }
  o.on("--threads LIST", Array, "KENNY_THREADS values (1,12)") { |v| opts[:threads] = v.map { |n| Integer(n) } }
  o.on("--requests N", Integer, "requests per run, split over the paths (40000)") { |v| opts[:requests] = v }
  o.on("--rounds N", Integer, "runs of each variant on each number of cores (5)") { |v| opts[:rounds] = v }
  o.on("--concurrency N", Integer, "ab's -c (32)") { |v| opts[:concurrency] = v }
  o.on("--paths LIST", Array, "paths to load (/posts,/posts/2)") { |v| opts[:paths] = v }
  o.on("--port N", Integer, "the port to serve on (47400)") { |v| opts[:port] = v }
  o.on("--keep", "keep the temporary directory (the app's copy, the binary, each run's stderr)") { opts[:keep] = true }
end
parser.parse!

Variant = Struct.new(:name, :env, :bin)
variants = [Variant.new("baseline", {}, nil)]
ARGV.each do |arg|
  name, settings = arg.include?(":") && arg.split(":", 2)[0] !~ /=/ ? arg.split(":", 2) : [arg, arg]
  env = settings.split(",").to_h do |kv|
    k, v = kv.split("=", 2)
    abort "#{arg}: expected KEY=VALUE, got #{kv.inspect}" if v.nil? || k.empty?
    [k, v]
  end
  bin = env.delete("BIN")
  abort "#{arg}: no binary at #{bin}" if bin && !File.executable?(bin)
  abort "two variants are named #{name}" if variants.any? { |v| v.name == name }
  variants << Variant.new(name, env, bin && File.expand_path(bin))
end
abort "ab (ApacheBench) is not installed" unless system("command -v ab >/dev/null 2>&1")
abort "#{opts[:app]}: no #{opts[:entry]}" unless File.exist?(File.join(opts[:app], opts[:entry]))
begin
  TCPServer.new("127.0.0.1", opts[:port]).close
rescue SystemCallError => e
  abort "port #{opts[:port]}: #{e.message} (--port N picks another)"
end

work = Dir.mktmpdir("kenny-server-memory")
at_exit { opts[:keep] ? warn("kept #{work}") : FileUtils.rm_rf(work) }
app = File.join(work, "app")
FileUtils.cp_r(opts[:app], app)
FileUtils.mkdir_p(File.join(app, "tmp/pids"))
binary = opts[:binary]
unless binary
  binary = File.join(work, "server")
  kenny = File.join(ROOT, "target/release/kenny")
  abort "no #{kenny}: cargo build --release" unless File.executable?(kenny)
  build_env = ENV["KENNY_RUBY"] ? {} : { "KENNY_RUBY" => RbConfig.ruby }
  warn "building #{opts[:entry]} ..."
  system(build_env, kenny, "build", opts[:entry], "-o", binary, chdir: app) || abort("kenny build failed")
end
abort "no binary at #{binary}" unless File.executable?(binary)

def http_code(port, path)
  Net::HTTP.start("127.0.0.1", port, open_timeout: 2, read_timeout: 30) { |h| h.get(path).code }
rescue SystemCallError, EOFError, Net::OpenTimeout, Net::ReadTimeout
  nil
end

def rss_kb(pid)
  `ps -o rss= -p #{pid}`.to_i
end

Run = Struct.new(:peak_mb, :rps, :minors, :majors)

# One server process: started, loaded, sampled, stopped.
def run_once(variant, threads, binary, app, opts, log)
  env = { "RAILS_ENV" => "production", "SECRET_KEY_BASE" => "bench" * 26, "PORT" => opts[:port].to_s, "KENNY_THREADS" => threads.to_s,
          "KENNY_GC_STATS" => "2" }.merge(variant.env)
  pid = Process.spawn(env, variant.bin || binary, chdir: app, out: File::NULL, err: log)
  started = 300.times.any? do
    break false if Process.wait(pid, Process::WNOHANG)
    http_code(opts[:port], opts[:paths].first) ? true : (sleep(0.1) && false)
  end
  abort "#{variant.name}: the server did not start (#{log})" unless started
  opts[:paths].each do |p|
    code = http_code(opts[:port], p)
    next if code == "200"
    abort "#{variant.name}: GET #{p} -> #{code.inspect}, expected 200 (are the app's databases and assets prepared? " \
          "See the top of this script). The server's stderr:\n#{File.read(log).lines.reject { |l| l.start_with?("[gc]") }.last(15).join}"
  end
  peak = 0
  done = false
  sampler = Thread.new do
    until done
      peak = [peak, rss_kb(pid)].max
      sleep 0.1
    end
  end
  n = [opts[:requests] / opts[:paths].size, 1].max
  seconds = 0.0
  opts[:paths].each do |p|
    out = `ab -k -q -c #{opts[:concurrency]} -n #{n} http://127.0.0.1:#{opts[:port]}#{p} 2>&1`
    rps = out[/^Requests per second:\s+([\d.]+)/, 1]&.to_f
    bad = out[/^Non-2xx responses:\s+(\d+)/, 1].to_i + out[/^Failed requests:\s+(\d+)/, 1].to_i
    abort "#{variant.name}: ab on #{p} failed:\n#{out}" unless rps && rps > 0 && $?.success?
    warn "#{variant.name}: #{bad} of #{n} requests to #{p} failed or were not 2xx" if bad > 0
    seconds += n / rps
  end
  peak = [peak, rss_kb(pid)].max
  done = true
  sampler.join
  Process.kill("TERM", pid)
  Process.wait(pid)
  pid = nil
  stats = File.read(log)
  Run.new(peak / 1024.0, n * opts[:paths].size / seconds, stats.scan(/^\[gc\] minor phases/).size, stats.scan(/^\[gc\] major phases/).size)
ensure
  if pid
    Process.kill("KILL", pid) rescue nil
    Process.wait(pid) rescue nil
  end
end

def median(xs)
  s = xs.sort
  s.size.odd? ? s[s.size / 2] : (s[s.size / 2 - 1] + s[s.size / 2]) / 2.0
end

# (the first start of a new binary is slowed by the OS's security scan)
variants.map { |v| v.bin || binary }.uniq.each_with_index do |b, i|
  run_once(Variant.new("warm-up", {}, b), opts[:threads].first, binary, app, opts.merge(requests: opts[:paths].size * 50), File.join(work, "warmup#{i}.err"))
end

results = Hash.new { |h, k| h[k] = [] }
opts[:rounds].times do |round|
  opts[:threads].each do |t|
    variants.rotate(round).each do |v|
      r = run_once(v, t, binary, app, opts, File.join(work, "#{v.name.gsub(/[^\w.-]/, '_')}-#{t}-#{round}.err"))
      results[[v.name, t]] << r
      warn format("round %d  %-24s %2d cores  %6.1f MB  %7.0f req/s  %d minor, %d major", round + 1, v.name, t, r.peak_mb, r.rps, r.minors, r.majors)
    end
  end
end

puts "#{File.basename(opts[:app])}: #{opts[:requests]} requests per run (ab -k -c #{opts[:concurrency]} on #{opts[:paths].join(', ')}), #{opts[:rounds]} rounds; medians (lowest-highest)"
puts format("%-24s %5s  %-26s %-28s %s", "variant", "cores", "peak RSS, MB", "req/s", "collections (minor+major)")
base = {}
variants.each do |v|
  opts[:threads].each do |t|
    rs = results[[v.name, t]]
    mb = rs.map(&:peak_mb)
    rps = rs.map(&:rps)
    base[t] ||= [median(mb), median(rps)]
    vs = v.name == "baseline" ? ["", ""] : [format(" %+.0f%%", 100 * (median(mb) / base[t][0] - 1)), format(" %+.0f%%", 100 * (median(rps) / base[t][1] - 1))]
    puts format("%-24s %5d  %-26s %-28s %d+%d", v.name, t, format("%.0f (%.0f-%.0f)%s", median(mb), mb.min, mb.max, vs[0]),
                format("%.0f (%.0f-%.0f)%s", median(rps), rps.min, rps.max, vs[1]), median(rs.map(&:minors)).round, median(rs.map(&:majors)).round)
  end
end
if opts[:threads].size > 1
  lo, hi = opts[:threads].minmax
  puts
  variants.each do |v|
    ratio = median(results[[v.name, hi]].map(&:peak_mb)) / median(results[[v.name, lo]].map(&:peak_mb))
    puts format("%-24s %d cores take %.2fx the memory of %d", v.name, hi, ratio, lo)
  end
end
