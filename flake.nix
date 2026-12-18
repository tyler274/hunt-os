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
            cargo-deny
            wasm-bindgen-cli
            binaryen
            cargo-leptos
            nodejs_22
            poppler-utils
            tectonic
            pkg-config
            git
            jq
          ] ++ lib.optionals stdenv.hostPlatform.isLinux [ bubblewrap util-linux coreutils ];

          mkShellWithProfile = profile: extraPackages: shellHook:
            pkgs.mkShell {
              name = "hunt-os-${profile}";
              packages = basePackages ++ extraPackages ++ pkgs.lib.optional (profile != "apply") pkgs.python3;
              HUNT_OS_DEV_SHELL = "1";
              HUNT_OS_SHELL_PROFILE = profile;
              inherit shellHook;
            };

          desktopPackages = pkgs.lib.optionals pkgs.stdenv.hostPlatform.isLinux (with pkgs; [
            webkitgtk_4_1
            gtk3
            libsoup_3
            cairo
            gdk-pixbuf
            glib
            glib-networking
            cacert
            dbus
            openssl
            librsvg
            gst_all_1.gst-plugins-base
            gst_all_1.gst-plugins-good
          ]);
        in
        {
          default = mkShellWithProfile "default" [ ] "";
          agent = mkShellWithProfile "agent" [ ] "";
          apply = mkShellWithProfile "apply" [
            (pkgs.python3.withPackages (ps: [ ps.playwright ]))
          ] ''
            export PLAYWRIGHT_BROWSERS_PATH="${pkgs.playwright-driver.browsers}"
          '';
          # glib-networking ships no setup hook, so the desktop shell has to
          # put its GIO module and the CA bundle on the command path itself.
          desktop = mkShellWithProfile "desktop" desktopPackages ''
            export GIO_EXTRA_MODULES="${pkgs.glib-networking}/lib/gio/modules''${GIO_EXTRA_MODULES:+:$GIO_EXTRA_MODULES}"
            if [ -z "$SSL_CERT_FILE" ]; then
              export SSL_CERT_FILE="${pkgs.cacert}/etc/ssl/certs/ca-bundle.crt"
            fi
            if [ -z "$NIX_SSL_CERT_FILE" ]; then
              export NIX_SSL_CERT_FILE="$SSL_CERT_FILE"
            fi
          '';
        };
    in
    {
      devShells = forAllSystems mkDevShells;
    };
}
