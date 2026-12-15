"""Compatibilidad con los lanzadores anteriores a belka-nix en Rust."""

import os
from pathlib import Path
import sys

if __name__ == "__main__":
    binary = Path(__file__).with_name("belka-nix")
    if not binary.is_file():
        binary = binary.parents[1] / "nix/target/release/belka-nix"
    os.execv(binary, [str(binary), *sys.argv[1:]])
