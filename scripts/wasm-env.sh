# Sourced by the scripts that build a wasm file which ships.
#
# Panic messages name the source file. For a dependency that is its place in the
# cargo folder, with the home directory of whoever builds it: written as /cargo
# instead, so the file neither shows it nor depends on it.
_remap="--remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo"
case " ${RUSTFLAGS:-} " in
  *" $_remap "*) ;;
  *) export RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }$_remap" ;;
esac
unset _remap
