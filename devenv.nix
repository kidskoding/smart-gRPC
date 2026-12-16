{pkgs, ...}: {
  languages.rust = {
    enable = true;
    channel = "nightly";
    version = "2026-12-10";
  };

  packages = with pkgs; [
    alejandra
    grpcurl
    protobuf

    bacon
    cargo-cache
    cargo-chef
    cargo-flamegraph
    cargo-generate
    cargo-info
    cargo-seek
    irust
    rusty-man
  ];

  git-hooks.hooks = {
    alejandra.enable = true;
    clippy = {
      enable = true;
      settings.denyWarnings = true;
    };
    rustfmt.enable = true;
  };
}
