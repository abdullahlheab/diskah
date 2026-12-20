# Releasing a new version

1. Raise `version` in [`Cargo.toml`](../Cargo.toml) and run `cargo check`, which also updates
   `Cargo.lock`. Versions are three numbers, such as 0.3.0. Commit both files.

2. Tag that commit with the same version. The message becomes the release notes, which people reach
   from **What is new** in the app.

   ```powershell
   git tag -a v0.3.0 -m "Faster scans and a search box."
   ```

3. Push both.

   ```powershell
   git push origin main v0.3.0
   ```

GitHub then runs the [release workflow](../.github/workflows/release.yml). It runs all tests, builds
the downloads for Windows, macOS and Linux, starts each on a fresh computer, updates an older version
to it, and only then publishes them all together. From that moment **Check for updates** finds them.

Copies of diskah that are already out there look for the downloads by name, so `diskah-setup.exe`,
`diskah-mac.dmg`, `diskah-linux-x86_64.AppImage` and `diskah-linux-aarch64.AppImage` must never be
renamed. The README links to those of the terminal version, `diskah-cli-…`.

If something fails, nothing is published. Fix it, delete the tag with
`git push --delete origin v0.3.0` and `git tag -d v0.3.0`, and start again from step 2.

To try the downloads without publishing anything, start the workflow by hand on GitHub under
**Actions**, **Release**, **Run workflow**. They are attached to the finished run, along with
pictures of diskah running on macOS and Linux.
