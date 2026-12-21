# The run times in RSpec's and Minitest's output, masked before comparing (sourced by
# tests/run.sh and expected.sh), and the directory the project is in (Minitest's backtraces
# have absolute paths): `... | sed "$mask" | sed "$(mask_dir)"` in the project's directory.
# RSpec quotes the ids in its rerun commands for some shells ($SHELL) and not for others
# (bash): one shell for every run that is compared.
export SHELL=/bin/sh
mask_dir() { printf 's|%s/||g' "$(pwd -P)"; }
mask='s/Finished in [0-9.e-]* seconds* (files took [0-9.e-]* seconds* to load)/Finished in X/; s/Finished in [0-9.e-]*s, [0-9.e-]* runs\/s, [0-9.e-]* assertions\/s\./Finished in X/; s/ = [0-9.]* s = / = X s = /'
