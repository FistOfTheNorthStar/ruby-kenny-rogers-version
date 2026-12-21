class Coupon
  def initialize(percent)
    raise ArgumentError, "between 0 and 100" unless (0..100).cover?(percent)
    @percent = percent
  end

  def apply(amount) = amount - amount * @percent / 100
end
