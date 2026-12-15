# OpenSSL::PKey::DH on given parameters: DH PARAMETERS in PEM and DER, key pairs on them,
# compute_key and derive, params_ok? and OpenSSL's errors, on RFC 7919's ffdhe2048 and
# RFC 3526's 2048-bit MODP group as OpenSSL writes them
require "openssl"

def t(label)
  r = yield
  puts "#{label}: #{r.inspect}"
rescue StandardError, NotImplementedError => e
  puts "#{label}: #{e.class}: #{e.message}"
end

FFDHE2048 = <<~PEM
  -----BEGIN DH PARAMETERS-----
  MIIBCAKCAQEA//////////+t+FRYortKmq/cViAnPTzx2LnFg84tNpWp4TZBFGQz
  +8yTnc4kmz75fS/jY2MMddj2gbICrsRhetPfHtXV/WVhJDP1H18GbtCFY2VVPe0a
  87VXE15/V8k1mE8McODmi3fipona8+/och3xWKE2rec1MKzKT0g6eXq8CrGCsyT7
  YdEIqUuyyOP7uWrat2DX9GgdT0Kj3jlN9K5W7edjcrsZCwenyO4KbXCeAvzhzffi
  7MA0BM0oNC9hkXL+nOmFg/+OTxIy7vKBg8P+OxtMb61zO7X8vC7CIAXFjvGDfRaD
  ssbzSibBsu/6iGtCOGEoXJf//////////wIBAg==
  -----END DH PARAMETERS-----
PEM
MODP2048 = <<~PEM
  -----BEGIN DH PARAMETERS-----
  MIIBCAKCAQEA///////////JD9qiIWjCNMTGYouA3BzRKQJOCIpnzHQCC76mOxOb
  IlFKCHmONATd75UZs806QxswKwpt8l8UN0/hNW1tUcJF5IW1dmJefsb0TELppjft
  awv/XLb0Brft7jhr+1qJn6WunyQRfEsf5kkoZlHs5Fs9wgB8uKFjvwWY2kg2HFXT
  mmkWP6j9JM9fg2VdI9yjrZYcYvNWIIVSu57VKQdwlpZtZww1Tkq8mATxdGwIyhgh
  fDKQXkYuNs474553LBgOhgObJ4Oi7Aeij7XFXfBvTFLJ3ivL9pVYFxg5lUl86pVq
  5RXSJhiY+gUQFXKOWoqsqmj//////////wIBAg==
  -----END DH PARAMETERS-----
PEM
RSA_PEM = <<~PEM
  -----BEGIN RSA PRIVATE KEY-----
  MIICXAIBAAKBgQDLArLIrSxas0/sipFpEMcv0tcm38zhk2/j03hvojz+j2eqN71K
  z3vo0CXM/kmPaH/Jsv+dSlwcxmz3fzpzQR6dk1fbqo41H+VpDs9ZUQLnZLS/wjU5
  uehW12ABeO8Nm9ciqLcpaMKbY6n/VhBtNXXCNumeB3n84eBHtO7wqT+A3QIDAQAB
  AoGAF5qktviLo7Adpt8lsRWmU0UshvSWmdPOuqqn4jL27JI3926rr7sYKSWqf39B
  hk8cLJOHbP5sX1wi51P/s87qhCqWdV17X4C+AlhqJ8IImiQhqsJ+BptZF+NzDvpQ
  zcT/cXzkxapZlQ3XtFa5PQ//cmQqg0gV9Lh9MsIAvCMcJvECQQD5l4VsJ4NGVnZz
  M7fmZg3XJOFbaadPVDafb3asDVnl++AjIgFK748mgidbquQ5XcOpDXwzXoh1tI8w
  /wqHLJNPAkEA0DkDvAZPEwYKtyPBQkkfir8TEwxOxoG9sohQTCZec24xCmllbLuM
  /1BapsHdESy+VPxErk3SRjXTJmxmeWnOEwJALT5ySTDAczepMSjm5TUKvT1KPK/i
  TFcPr8cc1AN3kGEgOD4pzdOvN2PQjqVjyaJdnX98TDOOuQeKDW+uEOLbsQJASqnn
  GOj6OcwU047Sob4uvUW+xTnIlY24Q+h1QpkPjTyaAS3B3Ldz26komFszthDhPwAm
  cIofOGXcjQ6ZwDecWQJBAJETAqc3kcb2pbLvHuWqIN43INI+bH5bTsmL7fOJzT7R
  CZZf7ItH0JllN+GJuQRnT/igchqc/0M1zgwPu6sbx6E=
  -----END RSA PRIVATE KEY-----
PEM

DH = OpenSSL::PKey::DH
seq = ->(*ints) { OpenSSL::ASN1::Sequence(ints.map { |i| OpenSSL::ASN1::Integer(i.to_i) }).to_der }
params = ->(k) { k.params.transform_values { |v| v&.num_bits } }
masked = ->(k) { k.inspect.sub(/0x\h+/, "0x...") }

puts "== DH PARAMETERS in PEM and DER"
der = FFDHE2048.lines[1...-1].join.unpack1("m")
dh = DH.new(FFDHE2048)
t("DH.new(PEM)") { [dh.class, dh.to_pem == FFDHE2048, dh.export == FFDHE2048, dh.to_s == FFDHE2048, dh.to_der == der] }
t("PKey.read(PEM)") { r = OpenSSL::PKey.read(FFDHE2048); [r.class, r.to_pem == FFDHE2048, r.to_der == der] }
t("DH.new(DER)") { r = DH.new(der); [r.class, r.to_pem == FFDHE2048, r.to_der == der] }
t("PKey.read(DER)") { r = OpenSSL::PKey.read(der); [r.class, r.to_pem == FFDHE2048, r.to_der == der] }
t("DH.new(object with to_der)") { DH.new(dh).to_pem == FFDHE2048 }
t("to_der") { [der.bytesize, dh.to_der.encoding] }
t("p") { [dh.p.class, dh.p.num_bits, dh.p.to_s(16)[0, 32], dh.p.to_s(16)[-16..]] }

der3 = seq.(dh.p, 2, 256)
dh3 = DH.new(der3)
t("three INTEGERs") { [dh3.to_der == der3, dh3.g.to_i, dh3.q&.num_bits] }
puts dh3.to_pem
t("three INTEGERs PEM") { r = OpenSSL::PKey.read(dh3.to_pem); [r.class, r.to_der == der3, DH.new(dh3.to_pem).to_der == der3] }
t("PKey.read(two INTEGERs)") { r = OpenSSL::PKey.read(seq.((1 << 1023) + 12345, 65537)); [r.class, r.p.num_bits, r.g.to_i] }

puts "== parameters"
t("p, q, g") { [dh.p.num_bits, dh.q.num_bits, dh.q.to_i == (dh.p.to_i - 1) / 2, dh.g.to_i] }
t("values") { [dh.pub_key, dh.priv_key, dh.public?, dh.private?] }
t("params") { params.(dh) }
t("oid") { dh.oid }
t("inspect") { [masked.(dh), masked.(DH.new(der)), masked.(OpenSSL::PKey.read(der))] }
modp = DH.new(MODP2048)
t("modp2048 q") { [modp.q.num_bits, modp.q.to_i == (modp.p.to_i - 1) / 2] }
g5 = DH.new(seq.(dh.p, 5))
t("ffdhe2048's p with g = 5") { [g5.q, g5.g.to_i, params.(g5)] }
t("DH.new") { e = DH.new; [e.p, e.q, e.g, e.pub_key, e.priv_key, e.public?, e.private?] }

puts "== key pairs"
k1 = OpenSSL::PKey.generate_key(dh)
k2 = OpenSSL::PKey.generate_key(dh)
t("generate_key(dh)") { [k1.class, k1.public?, k1.private?, params.(k1).slice("p", "q", "g")] }
t("generated values") { [k1.pub_key.class, k1.priv_key.class, k1.pub_key == dh.g.mod_exp(k1.priv_key, dh.p), k1.pub_key != k2.pub_key] }
t("generated key's parameters") { [k1.to_pem == FFDHE2048, k1.to_der == der, masked.(k1)] }
t("input unchanged") { [dh.public?, dh.private?, dh.pub_key] }
t("on three INTEGERs") { OpenSSL::PKey.generate_key(dh3).to_der == der }
pk = k1.public_key
t("public_key") { [pk.class, pk.public?, pk.private?, pk.pub_key, pk.priv_key, pk.to_der == der, masked.(pk)] }
t("public_key params") { params.(pk) }

puts "== key agreement"
t("compute_key") { k1.compute_key(k2.pub_key) == k2.compute_key(k1.pub_key) }
t("derive") { [k1.derive(k2) == k2.derive(k1), k1.derive(k2) == k1.compute_key(k2.pub_key)] }
t("secret") { s = k1.derive(k2); [s.encoding, s == k2.pub_key.mod_exp(k1.priv_key, dh.p).to_s(2)] }
y = dh.g.mod_exp(12345, dh.p)
t("fixed peer exponent") { k1.compute_key(y) == k1.pub_key.mod_exp(12345, dh.p).to_s(2) }
t("compute_key(Integer)") { k1.compute_key(y.to_i) == k1.compute_key(y) }
t("compute_key(non-residue)") { k1.compute_key(7).class }
# a peer exponent whose secret has a leading zero byte: the secret is unpadded
e = 2048
e += 1 until k1.pub_key.mod_exp(e, dh.p).num_bytes < 256
t("leading zero") do
  s = k1.compute_key(dh.g.mod_exp(e, dh.p))
  [s.bytesize < 256, s.getbyte(0) != 0, s == k1.pub_key.mod_exp(e, dh.p).to_s(2)]
end

puts "== params_ok?"
t("ffdhe2048") { dh.params_ok? }
t("modp2048") { modp.params_ok? }
t("ffdhe2048's p with g = 5") { g5.params_ok? }
t("p even") { DH.new(seq.(dh.p.to_i + 1, 2)).params_ok? }
t("g = 1") { DH.new(seq.(dh.p, 1)).params_ok? }
t("odd composite p") { DH.new(seq.((1 << 2048) - 1, 2)).params_ok? }
t("p = 23") { DH.new(seq.(23, 5)).params_ok? }

puts "== errors"
rsa = OpenSSL::PKey::RSA.new(RSA_PEM)
t("DH.new(junk)") { DH.new("junk") }
t("DH.new(RSA private key)") { DH.new(RSA_PEM) }
t("DH.new(RSA public key)") { DH.new(rsa.public_to_pem) }
t("PKey.read(junk)") { OpenSSL::PKey.read("junk") }
t("compute_key without a private value") { dh.compute_key(y) }
[0, 1, dh.p - 1, dh.p].each_with_index do |v, i|
  t("compute_key(#{%w[0 1 p-1 p][i]})") { k1.compute_key(v) }
end
t("derive(parameters)") { k1.derive(dh) }
t("derive(other parameters)") { k1.derive(OpenSSL::PKey.generate_key(modp)) }
t("the peer before the private value") { [(dh.compute_key(0) rescue $!.message), (dh.derive(dh) rescue $!.message)] }
t("generate_key on p = 23") { OpenSSL::PKey.generate_key(DH.new(seq.(23, 5))) }
t("generate_key on an even p") { OpenSSL::PKey.generate_key(DH.new(seq.(dh.p.to_i + 1, 2))) }
t("generate_key!") { dh.generate_key! }
t("set_pqg") { dh.set_pqg(dh.p, nil, dh.g) }
t("set_key") { dh.set_key(y, nil) }

puts "== parameter generation"
# (CRuby makes the parameters; Kenny raises NotImplementedError saying it doesn't: both print true)
def paramgen
  yield.is_a?(DH)
rescue NotImplementedError => e
  e.message.start_with?("DH parameter generation is not supported by Kenny")
end
t("DH.generate(512)") { paramgen { DH.generate(512) } }
t("DH.new(512)") { paramgen { DH.new(512) } }
t("generate_parameters") { paramgen { OpenSSL::PKey.generate_parameters("DH", "dh_paramgen_prime_len" => 512) } }
