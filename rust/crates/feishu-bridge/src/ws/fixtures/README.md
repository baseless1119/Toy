# Local TLS test fixtures — NOT production credentials

Generated locally with OpenSSL 3 for loopback-only WebSocket regression tests.
These are synthetic, untrusted CAs and a publicly distributed **test-only** server
private key. Never use these roots or this key in production or install them in
an OS trust store. The CA signing keys were discarded.

- `root.pem`: synthetic CA used only through a child process's `SSL_CERT_FILE`.
- `untrusted-root.pem`: unrelated CA, used to prove unknown issuers are rejected.
- `server.der`: leaf signed by `root.pem`; SAN is **only** DNS `localhost`.
  Connecting with IP `127.0.0.1` must fail hostname verification.
- `server-key.der`: public test-only EC P-256 PKCS#8 key for the loopback server.

Generated 2026-11-13, validity 3650 days. Tests do not bypass certificate time,
name, signature or trust verification. Expiration requires explicitly replacing
and reviewing these fixtures, not weakening verification. No system roots,
production keys, network downloads or certificate-generation commands are used
by the tests. Fixtures are not part of the CLI/GUI release archive.

Generation used EC P-256 keys; CA `basicConstraints=critical,CA:TRUE` and
`keyUsage=critical,keyCertSign,cRLSign`; leaf `CA:FALSE`, `digitalSignature`,
`extendedKeyUsage=serverAuth`, `subjectAltName=DNS:localhost`. Leaf serial is 1.
Certificates use `openssl req -x509` / `openssl x509 -req`; leaf/key DER conversion
uses `openssl x509 -outform DER` / `openssl pkcs8 -topk8 -nocrypt -outform DER`.
