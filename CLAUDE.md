# rayforce-rs

- `make` is the command index: `make` alone lists the targets. A CI step that
  does real work calls a target, never a spelled-out command; a new one gets a
  target first. Setup steps (checkout, caches, toolchain and tool installs) stay
  inline.
- Tool versions live where the Pins block at the top of the Makefile says. Never
  write a version into a workflow; CI reads cargo tool versions with
  `make -s tool-spec TOOL=<name>`.
- `make ci` is the gate a pull request must pass. See CONTRIBUTING.md.
