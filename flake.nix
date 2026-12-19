{
  description = "PaperPad development environment";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-26.05-darwin";
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    mbx = {
      url = "github:jdx/mr-boxington/v1.32.0";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs = { nixpkgs, rust-overlay, mbx, ... }: {
    devShells = nixpkgs.lib.genAttrs [
      "aarch64-darwin"
      "x86_64-darwin"
      "aarch64-linux"
      "x86_64-linux"
    ] (system:
      let
        pkgs = import nixpkgs { inherit system; overlays = [ rust-overlay.overlays.default ]; };
        rust = pkgs.rust-bin.stable."1.97.1".minimal.override {
          extensions = [ "rustfmt" "clippy" ];
          targets = [ "armv7-unknown-linux-musleabihf" ];
        };
        rustquty = pkgs.rustPlatform.buildRustPackage rec {
          pname = "rustquty";
          version = "0.6.1";
          src = pkgs.fetchCrate {
            inherit pname version;
            hash = "sha256-rWXQdvpIa1Z16HdvoAW+V5ebNK3K/FmrXoPCmZ7wutw=";
          };
          cargoHash = "sha256-zpVcCs8x00KJt29TuQjH0mdIantJcU2co3k5e3CJ19s=";
        };
        commonPackages = with pkgs; [ rust rustquty gnumake bash llvmPackages.llvm file jq python3 ffmpeg-headless ];
        mbxPackage = mbx.packages.${system}.mbx;
      in {
        default = pkgs.mkShell {
          packages = commonPackages;
        };
        mbx = pkgs.mkShell {
          packages = commonPackages ++ [ mbxPackage ];
          shellHook = ''
            export PATH="${mbxPackage}/libexec/mbx:$PATH"
          '';
        };
      });
  };
}
