# Only what a Linux build reads, so that a change elsewhere doesn't build it again.
{ lib }:
let
  root = ../..;
in
lib.fileset.toSource {
  inherit root;
  fileset = lib.fileset.unions [
    ../../Cargo.toml
    ../../Cargo.lock
    ../../LICENSE
    ../../NOTICE
    ../../client/app/src/main/jni/pyrowave-renderer/prebuilt/include
    ../../client/protocol
    ../../docs
    ../../kernel
    ../../packaging/dkms
    ../../packaging/linux
    (lib.fileset.difference ../../rust (
      lib.fileset.unions [
        (lib.fileset.maybeMissing ../../rust/web/node_modules)
        (lib.fileset.maybeMissing ../../rust/web/dist)
      ]
    ))
    ../../tests
    ../../www/public/favicon.svg
  ];
}
