RSpec.describe Coupon do
  it "takes a percentage off" do
    expect(Coupon.new(10).apply(200)).to eq(180)
  end

  it "refuses more than everything" do
    expect { Coupon.new(101) }.to raise_error(ArgumentError, /between/)
  end
end
