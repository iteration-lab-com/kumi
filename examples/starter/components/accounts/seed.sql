-- Two accounts to sign in with in development: ada@dev.example and grace@dev.example, both
-- with the password `kumi-demo` (the hash is what `kumi password kumi-demo` prints).
-- Ada is an admin, so the pages for admins open in development without a step by hand; Grace
-- is a user. A seed file is loaded by `kumi serve` and by the tests, never by a server you
-- deploy.
INSERT INTO users (id, email, name, role, password_hash, verified_ms, created_ms) VALUES (1, 'ada@dev.example', 'Ada', 'admin', '$scrypt$ln=4,r=8,p=1$HISkVdE4ovBXwnE61RJ5VA$uBxkTM4xeDMVBgmUuBVVfM7lZ1h6eqsy+mt/NBBNilM', 1790000000000, 1790000000000), (2, 'grace@dev.example', 'Grace', 'user', '$scrypt$ln=4,r=8,p=1$HISkVdE4ovBXwnE61RJ5VA$uBxkTM4xeDMVBgmUuBVVfM7lZ1h6eqsy+mt/NBBNilM', 1790000000000, 1790000000000);
