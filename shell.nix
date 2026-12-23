{
  pkgs ? import <nixpkgs> { },
}:

pkgs.mkShell {
  nativeBuildInputs = with pkgs; [
    pkg-config
    rustPlatform.bindgenHook
  ];

  buildInputs = with pkgs; [
    krb5
    (perl.withPackages (ps: [ ps.JSON ]))
    (python3.withPackages (ps: [ ps.psycopg ]))
  ];

  DATABASE_URL = "postgres://test:1234@localhost/test";
}
