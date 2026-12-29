# Making a release

1. Change the version in `Cargo.toml`, `app/src-tauri/Cargo.toml` and
   `app/src-tauri/tauri.conf.json`, then merge that to main.
2. In a clean Ubuntu 24.04, install the Tauri packages, the Tauri CLI and
   [cargo-about](https://github.com/EmbarkStudios/cargo-about), and run
   `scripts/release-linux.sh`. A build made on a newer system won't start on
   an older one.
3. Try the files in the target directory's `release/bundle/dist/`. Check a film
   and play a sound with the AppImage on a system newer than Ubuntu 24.04,
   where mixing its libraries with the computer's shows up. Then put those
   same files on the releases page with the tag `v<version>`.

The script adds the licence of every library that ends up in the files and
writes `SHA256SUMS`. ffmpeg isn't in them. The .deb asks for the system's
package and the AppImage uses the one on the computer.
