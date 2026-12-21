# The run times in RSpec's and Minitest's output, masked before comparing (sourced by
# tests/run.sh and expected.sh).
mask='s/Finished in [0-9.e-]* seconds* (files took [0-9.e-]* seconds* to load)/Finished in X/; s/Finished in [0-9.e-]*s, [0-9.e-]* runs\/s, [0-9.e-]* assertions\/s\./Finished in X/; s/ = [0-9.]* s = / = X s = /'
