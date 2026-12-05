# File upload & ingestion — checks

Commit and push step 5 first: the run builds what GitHub has. Then, on GitHub, the server's
repository → Actions → Release → Run workflow, branch `master`. A run by hand only tests and
packages: a release is made from a version tag alone.

## Windows with fs4

- [ ] `test (windows-latest)` passes
- [ ] `package (windows-x64)` passes
