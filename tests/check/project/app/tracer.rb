class Tracer
  def start
    @trace = TracePoint.new(:call) { |tp| puts tp.method_id }
    @trace.enable
  end

  def strings
    ObjectSpace.each_object(String).count
  end

  # (fine: classes are tracked)
  def classes
    ObjectSpace.each_object(Class).count
  end
end
