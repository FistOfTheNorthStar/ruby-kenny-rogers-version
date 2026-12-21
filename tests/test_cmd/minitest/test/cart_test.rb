require "test_helper"
class CartTest < Minitest::Test
  def setup = @cart = Cart.new.add("tea", 300, 2).add("mug", 950)
  def test_total = assert_equal(1550, @cart.total)
  def test_fail_number = assert_equal(1551, @cart.total)
  def test_fail_hash = assert_equal({ items: [], total: 0 }, @cart.to_h)
  def test_fail_string_diff = assert_equal("tea\ncup\n", @cart.names.join("\n") + "\n")
  def test_error = assert_equal("tea", @cart.cheapest)
  def test_skip = skip("later")
  def test_raises = assert_raises(ArgumentError) { @cart.add("x", 1, 0) }
  def test_wrong_raise = assert_raises(KeyError) { @cart.add("x", 1, 0) }
  def test_output = assert_output("hi\n") { puts "ho" }
  def test_mock
    m = Minitest::Mock.new
    m.expect(:info, nil, ["total 1550"])
    m.info("total #{@cart.total}")
    m.verify
  end
  20.times { |i| define_method("test_gen_#{i}") { assert_equal i + 1, Cart.new.add("a", i + 1).total } }
end
describe Cart do
  before { @cart = Cart.new }
  it("is empty") { _(@cart.items).must_be_empty }
  it("fails") { _(@cart.total).must_equal 3 }
end
