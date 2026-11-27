# Baleen

Baleen is a local-first file decluttering app. The frontend uses plain HTML, CSS, and JavaScript. A Rust HTTP server handles imports and file operations, and SQLite stores the local review index.

## Run locally

Install a current stable Rust toolchain, then run:

```sh
cargo run
```

Open <http://127.0.0.1:7331>. Baleen binds only to `127.0.0.1`. Stop it with `Ctrl+C` in the terminal.

## Review and permanent deletion

1. Choose files explicitly. Baleen imports a separate copy into its managed storage and never scans folders.
2. Review items one at a time. **Keep** retains an item; **Mark for removal** only adds it to the marked list.
3. Open **Marked**, review the full list, and select the originals to remove.
4. In the next dialog, type `DELETE SELECTED ORIGINALS` and confirm. Baleen asks the browser for read/write permission, checks that each original still matches the imported file, then removes only the selected original files and Baleen’s matching copies.

There is no Baleen Trash or Undo after this final action. If an original changed, is unavailable, or permission is denied, Baleen leaves it in place. Entries imported by the older file-input flow or without a retained browser handle remain visible but cannot be selected for original deletion; import them again through a supported browser to link them.

The browser-based file removal method is not supported by every browser and can change. Baleen checks for the required selection and removal APIs and disables original deletion for items without a usable saved handle. Test with disposable files before using important data. This operation removes the file’s directory entry; it does not promise forensic erasure from backups, SSD wear-leveling, or filesystem journals.

## Local data and storage

- Rust stores imported copies and the SQLite database under `%LOCALAPPDATA%/Baleen` on Windows, `$XDG_DATA_HOME/Baleen` on Linux/macOS, or `~/.local/share/Baleen` when `XDG_DATA_HOME` is unset.
- The `files/` folder holds Baleen’s working copies; `trash/` may contain items from an older Baleen version. SQLite stores names, sizes, types, review state, and generated IDs. It does not store source filesystem paths.
- The browser’s IndexedDB database `baleen-local-file-handles` stores file handles and SHA-256 fingerprints only for files the user explicitly selected through the supported file picker. The handle is used only after the user reviews the item and confirms deletion. Baleen does not send that handle or an arbitrary path to Rust.
- The size shown in Baleen is the total size of its tracked file copies. It excludes SQLite bookkeeping, filesystem overhead, and small browser-local file references.
- **Storage & data controls** shows Baleen’s managed folder and imported file-size total. **Clear all Baleen data** removes Baleen’s copies and index after the user types `CLEAR BALEEN DATA`; it does not delete the original files.
- To remove saved browser handles, clear this site’s local storage in browser settings. Doing so may make already-imported originals ineligible for deletion through Baleen; the originals themselves are unaffected.
- Baleen does not move items during startup. Older Baleen Trash entries stay where they were and remain available for restore; previously tracked Windows Recycle Bin items remain managed as such.

## Safe previews and file support

Baleen can import arbitrary file types up to 50 MB each. PNG, JPEG, GIF, and WebP receive image previews. Other formats appear as safe metadata cards; Baleen does not execute or interpret imported content. A user may download a Baleen copy and open it outside the app.

## Security decisions

- The service binds to loopback and mutation endpoints require a matching local `Origin` and `Host`.
- Browser requests send generated Baleen IDs, never filesystem paths. Original file handles remain in browser-local storage; Rust can only access Baleen’s managed directory.
- SQLite queries use bound parameters. File names are sanitized for storage and rendered as text.
- The server caps uploads at 50 MB per file and stores imported data beneath Baleen’s managed directory. It checks managed directories for symlink escapes.
- No cloud sync, remote storage, analytics, telemetry, external APIs, API keys, or third-party data transfer are used. Baleen does not log file contents or document metadata.

## Demo and limitations

- You can try pretty much any files, but please refrain from using your important files if you're just testing it out! I suggest trying out screenshots first, then revisit the path where you opened the screenshot to verify if it is deleted on your end.
- KEEP IN MIND: it doesn't go to recycle bin, once you delete it, it's gone forever!

## How to run it

- You'll have to download the zip file of it first, I have not published it properly yet, so that is the best I can do as of the moment!
- Go to the src folder and click the "Start baleen.bat", it's a windows batch file
- If the startup page doesn't work, please run this on console using the inspect element (within the baleen local host):
  localStorage.removeItem('baleen-started');
  location.reload();
  
