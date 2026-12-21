require "objspace"

RSpec.describe "bytecode" do
  it "compiles" do
    expect(RubyVM::InstructionSequence.compile("1 + 1").eval).to eq(2)
  end
end
