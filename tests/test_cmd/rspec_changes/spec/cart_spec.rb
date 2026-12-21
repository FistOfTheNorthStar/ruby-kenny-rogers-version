RSpec.describe Cart do
  subject(:cart) { described_class.new }
  let(:filled) { cart.add("tea", 300, 2).add("mug", 950) }

  it { is_expected.to have_attributes(items: []) }
  it "totals" do
    expect(filled.total).to eq(1550)
  end
  it "rejects bad qty" do
    expect { cart.add("x", 1, 0) }.to raise_error(ArgumentError, /positive/)
  end
  it "fails on a number" do
    expect(filled.total).to eq(1551)
  end
  it "fails on a hash diff" do
    expect(filled.to_h).to eq({ items: [{ name: "tea", price: 300, qty: 2 }, { name: "mug", price: 900, qty: 1 }], total: 1550 })
  end
  it "fails on a multi-line string diff" do
    expect(filled.names.join("\n") + "\n").to eq("tea\ncup\n")
  end
  it "errors with NoMethodError" do
    expect(filled.cheapest).to eq("tea")
  end
  it "fails a multi-line expectation" do
    expect(filled.names)
      .to contain_exactly("tea",
                          "cup")
  end
  it "uses doubles" do
    logger = double("logger")
    expect(logger).to receive(:info).with("total 1550").twice
    logger.info("total #{filled.total}")
  end
  it "aggregates", :aggregate_failures do
    expect(filled.total).to be > 2000
    expect(filled.names).to include("spoon")
  end
  pending "pending that fails" do
    expect(filled.discount(10)).to eq(0)
  end
  it "is skipped", skip: "not now" do
  end
  context "with shared examples" do
    shared_examples "priced" do |n| it("costs #{n}") { expect(filled.items.map(&:price)).to include(n) } end
    include_examples "priced", 300
    include_examples "priced", 301
  end
  20.times { |i| it("generated #{i}") { expect(cart.add("a", i + 1).total).to eq(i + 1) } }
end

RSpec.describe Cart, "with a coupon" do
  subject(:cart) { described_class.new.add("tea", 400, 2) }

  it "takes the coupon off the total" do
    cart.coupon = Coupon.new(25)
    expect(cart.total).to eq(600)
  end

  it "fails where the file says it does" do
    expect(cart.subtotal).to eq(801)
  end
end
