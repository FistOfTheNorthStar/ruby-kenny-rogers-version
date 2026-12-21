require "coupon"

class Cart
  Item = Struct.new(:name, :price, :qty)
  attr_reader :items
  def initialize; @items = []; end
  def add(name, price, qty = 1)
    raise ArgumentError, "qty must be positive" unless qty.positive?
    @items << Item.new(name, price, qty)
    self
  end
  def coupon=(coupon); @coupon = coupon; end
  def total = (@coupon ? @coupon.apply(subtotal) : subtotal)
  def subtotal = @items.sum { |i| i.price * i.qty }
  def names = @items.map(&:name)
  def discount(pct) = (total * (100 - pct) / 100.0).round(2)
  def cheapest = @items.min_by(&:price).name
  def to_h = { items: @items.map(&:to_h), total: total }
end
