# Sourced (bash) by the scripts that build a wasm file or a program that ships.
#
# Panic messages name the source file. For a dependency that is its place in the
# cargo folder, with the home directory of whoever builds it: written as /cargo
# instead, so the file neither shows it nor depends on it.
#
# The flags go into CARGO_ENCODED_RUSTFLAGS, where a path may hold spaces. Your
# own are kept: those in CARGO_ENCODED_RUSTFLAGS or, as cargo has it, without
# that variable those in RUSTFLAGS. Cargo takes flags from one place only, so
# `build.rustflags` and `target.*.rustflags` of a cargo config file do NOT apply
# to these builds; pass such flags in RUSTFLAGS.

# add_rustflags FLAG...: appends flags that are not there yet.
add_rustflags() {
  local sep=$'\x1f' flag
  local -a own=()
  if [ -z "${CARGO_ENCODED_RUSTFLAGS+set}" ]; then
    IFS=' ' read -r -a own <<<"${RUSTFLAGS:-}"
    CARGO_ENCODED_RUSTFLAGS=
    [ ${#own[@]} -eq 0 ] || CARGO_ENCODED_RUSTFLAGS=$(IFS=$sep; printf '%s' "${own[*]}")
  fi
  for flag in "$@"; do
    case "$sep$CARGO_ENCODED_RUSTFLAGS$sep" in
      *"$sep$flag$sep"*) ;;
      *) CARGO_ENCODED_RUSTFLAGS=${CARGO_ENCODED_RUSTFLAGS:+$CARGO_ENCODED_RUSTFLAGS$sep}$flag ;;
    esac
  done
  export CARGO_ENCODED_RUSTFLAGS
}
add_rustflags "--remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo"
