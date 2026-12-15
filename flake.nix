{
  description = "HuntOS — reproducible Rust, WASM, and Python devShells";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    rust-overlay.url = "github:oxalica/rust-overlay";
    rust-overlay.inputs.nixpkgs.follows = "nixpkgs";
  };

  outputs = { self, nixpkgs, rust-overlay }:
    let
      supportedSystems = [
        "x86_64-linux"
        "aarch64-linux"
        "x86_64-darwin"
        "aarch64-darwin"
      ];

      forAllSystems = f:
        nixpkgs.lib.genAttrs supportedSystems (system: f system);

      mkPkgs = system:
        import nixpkgs {
          inherit system;
          overlays = [ rust-overlay.overlays.default ];
        };

      mkDevShells = system:
        let
          pkgs = mkPkgs system;
          rustToolchain = pkgs.rust-bin.fromRustupToolchainFile ./rust-toolchain.toml;

          basePackages = with pkgs; [
            rustToolchain
            clang
            lld
            python3
            cargo-deny
            wasm-bindgen-cli
            binaryen
            poppler-utils
            pkg-config
            git
          ];

          mkShellWithProfile = profile: extraPackages:
            pkgs.mkShell {
              name = "hunt-os-${profile}";
              packages = basePackages ++ extraPackages;
              HUNT_OS_DEV_SHELL = "1";
              HUNT_OS_SHELL_PROFILE = profile;
            };

          desktopPackages = pkgs.lib.optionals pkgs.stdenv.hostPlatform.isLinux (with pkgs; [
            webkitgtk_4_1
            gtk3
            libsoup_3
            cairo
            gdk-pixbuf
            glib
            dbus
            openssl
            librsvg
          ]);
        in
        {
          default = mkShellWithProfile "default" [ ];
          agent = mkShellWithProfile "agent" [ ];
          desktop = mkShellWithProfile "desktop" desktopPackages;
        };
    in
    {
      devShells = forAllSystems mkDevShells;
    };
}
