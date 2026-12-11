{
  description = "plane9: x86_64 kernel (Rust nightly + bootloader 0.11) run on QEMU";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    fenix = {
      url = "github:nix-community/fenix";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs =
    { nixpkgs, fenix, ... }:
    let
      system = "x86_64-linux";
      pkgs = nixpkgs.legacyPackages.${system};
      fx = fenix.packages.${system};
      toolchain = fx.combine [
        (fx.latest.withComponents [
          "cargo"
          "rustc"
          "rust-std"
          "rustfmt"
          "rust-src"
          "llvm-tools-preview"
        ])
        fx.targets.x86_64-unknown-none.latest.rust-std
      ];
    in
    {
      devShells.${system}.default = pkgs.mkShell {
        packages = [
          toolchain
          fx.latest.rust-analyzer
          pkgs.qemu
        ];
        RUST_SRC_PATH = "${toolchain}/lib/rustlib/src/rust/library";
      };

      formatter.${system} = pkgs.nixfmt-rfc-style;
    };
}
