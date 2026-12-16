{pkgs, ...}: {
  languages.rust = {
    enable = true;
    toolchainFile = ./rust-toolchain.toml;
  };

  packages = with pkgs; [
    alejandra
    grpcurl
    protobuf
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
