# Getting started

A desktop database client for MySQL, MariaDB, PostgreSQL, SQLite, MongoDB, and Redis in one window.

## Installation

Download the file for your operating system from the GitHub Releases page.

| Operating system                         | File                             | Description                                                                            |
| ---------------------------------------- | -------------------------------- | -------------------------------------------------------------------------------------- |
| Windows 10/11 (64-bit)                   | `DBique_<version>_x64-setup.exe` | The installer.                                                                         |
| macOS 11 or later (Apple Silicon, Intel) | `DBique_<version>_universal.dmg` | Open it and drag DBique into the Applications folder.                                  |
| Linux (x86_64)                           | `.AppImage`, `.deb`, `.rpm`      | `chmod +x` the AppImage, then run it. Install `.deb`/`.rpm` with your package manager. |

- The downloads are not code-signed, so the operating system warns once. On Windows, click **More info › Run anyway** in SmartScreen. On macOS, click **Open Anyway** at the bottom of **System Settings › Privacy & Security**.
- The Windows installer asks for the install folder and desktop shortcut; click **Install**. Its language follows Windows.
- To remove DBique, use Windows **Settings › Apps**. Unless **Also delete connections and settings** is checked, connections and settings stay. Saved passwords stay in Windows Credential Manager.
- Windows needs WebView2. Windows 11 includes it. On Windows 10, if the app does not open or shows a blank window, install Microsoft's WebView2 runtime.
- On Linux, saving passwords needs a secret service such as GNOME Keyring or KWallet to be running.
- The macOS and Linux builds are experimental.
- Only one DBique runs at a time. Starting it again brings the open window to the front.
- The minimum window size is 800 × 500.

## Updates

- DBique checks GitHub Releases 5 seconds after it starts, then every hour until it has downloaded a newer version. If the check fails, nothing is shown.
- A newer version is only announced, not downloaded: a `DBique X.Y.Z is available` notification with a **Download** button appears once, and an **Update** button (a download arrow) appears at the bottom right of the sidebar. The button stays after you close the notification. If you don't want the update, don't click either.
- Either one downloads the update in the background and verifies its signature. While it downloads, the button shows a spinner; when it is done, it turns into a green **Restart** icon. Click it to install the update and restart. If a query is running or a tab has unapplied edits, DBique asks first. If the install fails, an `Update failed` notification appears and the current version stays. Open tabs come back unless **Restore tabs on startup** in [Settings](10-settings.md) is **Never**. On the first start of the new version, an `Updated to DBique X.Y.Z` notification appears; **What's new** opens the release notes.
- To check yourself, click **Check for updates** in the **About** section of [Settings](10-settings.md). If you have the newest version, it says `Up to date`.
- On Windows the installer runs quietly, with no window. `.deb`/`.rpm` installs on Linux may ask for an administrator password.

## Creating your first connection

With no connections, the sidebar shows a **New connection** button. The `+` button on the `Connections` row at the top of the sidebar works too.

1. Click **New connection**.
2. Fill in the fields using the table below.
3. Click **Test** at the bottom left of the dialog. The result appears next to the button.
4. Click **Save**.

### Fields

Pick one of the three sections on the left: **General**, **SSH**, or **Options**. A dot next to a section's name means something in it is on (the SSH tunnel, Production, or Read-only). If a required field in another section is empty when you click Test or Save, that section opens. The table lists the connection fields in **General**.

| Field                         | Description                                                                                                                                                                                                                                                                                                                                |
| ----------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| Name                          | The name shown in the sidebar. Required. Example: `orders-primary`                                                                                                                                                                                                                                                                         |
| Folder                        | The default is `(root)` (outside any folder).                                                                                                                                                                                                                                                                                              |
| Engine                        | Choose one of the six engine cards. A MariaDB connection made as MySQL earlier keeps working; **Edit** can switch it to **MariaDB**. The port resets to its default (3306, 5432, 27017, 6379); a port you typed is left alone. [SQLite](12-sqlite.md) asks for a database file instead of a server. See also [PostgreSQL](13-postgres.md). |
| Host / Port                   | The server address and port. The default host is `127.0.0.1`.                                                                                                                                                                                                                                                                              |
| Username                      | For Redis, enter one only when you use ACL users.                                                                                                                                                                                                                                                                                          |
| Password                      | Leave it empty to connect without a password.                                                                                                                                                                                                                                                                                              |
| Database                      | Optional. For MySQL, the default schema; for PostgreSQL, the database to connect to first (blank means the one named after the user); for MongoDB, the default database; for Redis, the DB number (e.g. `0`).                                                                                                                              |
| Auth database                 | MongoDB only. The database the user was created in (`authSource`). Empty means `admin`.                                                                                                                                                                                                                                                    |
| Use TLS                       | The server must support TLS.                                                                                                                                                                                                                                                                                                               |
| CA certificate                | Shown when TLS is on. Choose the PEM file of the CA that signed the server certificate with **Choose…**. Needed when the CA is not a default trusted root, such as a company CA. Only the path is saved; a missing file or one with no PEM certificate gives an error before connecting.                                                   |
| Skip certificate verification | Shown when TLS is on. The server certificate and host name are not verified, so a man in the middle would go unnoticed. Use it only for test servers. The CA certificate is not used while it is on.                                                                                                                                       |
| SRV record (mongodb+srv)      | MongoDB only. See below.                                                                                                                                                                                                                                                                                                                   |
| Production / Read-only        | Switches in the **Options** section. See "Production protection" below.                                                                                                                                                                                                                                                                    |

### MongoDB SRV (Atlas and similar)

If the cluster address starts with `mongodb+srv://` (for example MongoDB Atlas), turn on **SRV record (mongodb+srv)**.

- In Host, enter only the cluster host name. Example: `cluster0.example.net`
- The port is not used.
- Logins are authenticated against the `admin` database.

### When does the connection happen?

DBique connects not when you save or click Test, but the first time you expand a connection or run a query. No response within 10 seconds counts as failed. The error appears in the sidebar or the results area. For fixes, see Troubleshooting in [Shortcuts and tips](11-tips.md).

### Editing, duplicating and deleting a connection

- Edit: right-click › **Edit**. Leaving Password empty keeps the stored password. To remove it, check **Clear stored password**.
- Duplicate: right-click › **Duplicate**. A `name (copy)` with the same settings and stored passwords (including the SSH password or key passphrase) appears below the original, and its edit dialog opens. Cancelling the dialog keeps the copy.
- Delete: right-click › **Delete**. After you confirm, the connection and its stored password are deleted.

## Organizing with folders

Folders can be nested.

1. Click the folder button (**New folder**) at the top of the sidebar. To create one inside a folder, right-click it and choose **New folder**.
2. Enter a **Name** and, if needed, choose **Parent**.
3. Right-click a folder and choose **New connection** to create a connection inside it.

- Rename a folder with right-click › **Rename**. Changing **Parent** in the same dialog moves it; a folder cannot be moved into itself or its own subfolders.
- To move a connection, change **Folder** in its edit dialog. There is no drag-and-drop.
- A folder can be deleted only when empty; otherwise you get `Folder is not empty; move or delete its items first`.
- Folders come first, then connections by name. Folders start out expanded.

## Production protection

Two options per connection, in the **Options** section of the connection dialog.

| Option         | When on                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                |
| -------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Production** | A `PROD` tag appears on the connection's sidebar row, the editor card header, the AI's Run card header, and confirmation dialogs, and the connection's query tabs get a small red dot on the engine icon. A confirmation appears before any **write statement** runs (MySQL `INSERT`/`UPDATE`/`DROP` etc., MongoDB `insert`/`update`/`drop` etc., Redis `SET`/`DEL` etc.). Reads are not confirmed. Writes from menus and panels (delete, rename, import, restore, kill, etc.) keep their own confirmation, which starts with a red warning and has a red confirm button. Redis **Monitor** will not open. A panel's auto-refresh cannot be set shorter than 10 seconds. [Query history](03-query.md) is not recorded. |
| **Read-only**  | **Writes are refused** however they are issued (`"name" is a read-only connection: writes are refused`). The write items of menus and the **Edit** button of Table info are dimmed and disabled. For MySQL the session starts in `READ ONLY` transaction mode, so the server refuses writes as well.                                                                                                                                                                                                                                                                                                                                                                                                                   |

- The two are independent. For a production server, turning both on is safest.
- Whether a statement is a write is decided by reading it. Unknown commands count as writes, so you may see the confirmation more often than needed.
- In the editor card header, `RO` means read-only and `SSH` means the connection goes through an SSH tunnel.

## SSH tunnel

If the database sits behind an SSH server (a bastion), turn on **Connect through an SSH tunnel** in the **SSH** section. Host in the connection fields becomes **DB host**: the database's address **as seen from the SSH server** (for example `mysql` or `10.0.0.5`), or `127.0.0.1` when the database runs on the SSH server. The SSH user and password are the SSH server's account; the username and password in the connection fields are the database's.

If Host already holds an address when you turn the tunnel on, it moves to SSH host and DB host becomes `127.0.0.1`. Turning the tunnel off restores it; the SSH fields are used again when you turn it back on.

| Field                  | Description                                                                                                                                                                                      |
| ---------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| SSH host / port / user | The SSH server address (default port 22) and the login user.                                                                                                                                     |
| Login                  | **Password** (the SSH password) or **Private key** (choose the key file with **Choose…**; enter the Key passphrase if the key has one). Only the key file's path is stored.                      |
| Verify host key        | When on (the default), the server's host key fingerprint (`SHA256:…`) is shown on the first connection and you must click **Trust**. The fingerprint is saved; a different key later is refused. |

- The tunnel opens on the first connection and closes when you close or edit the connection. **Test** goes through the tunnel too.
- The SSH password and key passphrase are stored only in the operating system keyring.
- TLS works through the tunnel too: the server certificate is checked against the DB host name as entered, not the tunnel's local address. SRV (mongodb+srv) cannot be used with a tunnel.
- The `The SSH host key of … changed` error means the server was reinstalled or someone is intercepting the connection. Clear the key with **Forget** and trust it again only when you are sure.
- If the SSH server does not answer the login within 10 seconds after the key exchange, you get `Timed out logging in to the SSH server …`.

## Exporting and importing connections

Use the `…` button on the `Connections` row at the top of the sidebar. With no connections, an **Import connections…** button is also shown.

- **Export connections…**: asks twice for an export **passphrase** (at least 8 characters), then writes the folders and all connections to the JSON file (`{"dbique": 1, …}`) you choose. **Database passwords, SSH passwords, and key passphrases are included, but encrypted with your passphrase** (PBKDF2 + ChaCha20-Poly1305). The passphrase is stored nowhere, so if you forget it the passwords in the file cannot be recovered. For SSH keys only the file path is included, and the AI API key is never exported.
- **Import connections…**: after you choose a file, a preview appears (the number of new connections, a list of names and addresses, the number of new folders). A connection with the same name, host, and port (for SQLite: name and file) that already exists is **skipped** (`already exists`). Only connections that existed before the import count, so entries of the file that share name, host, and port are all imported. Nothing is added until you click **Import**; the folder structure is recreated (a folder with the same name is reused). Every item gets a new ID.
- If the file has saved passwords, the preview shows a **Passphrase** field. Enter the export passphrase and click **Import**; the new connections' passwords are saved in the operating system keyring. Skipped connections are not touched. A wrong passphrase adds nothing and shows an error. If you do not know it, **leave the field empty** to import without passwords.
- A connection whose server settings (host, port, user, TLS, SSH, and so on) differ from those at export time (the file may have been edited) is imported without its password, and a notice says how many. It stays until you dismiss it. Check that such a connection points at the right server before you enter a password.
- A connection imported without a password needs it entered before connecting: edit it and type the password (the field says `Not set`).
- If the file is not a DBique file or its folders are inconsistent, nothing is added and the reason is shown.

## Where are passwords stored?

- Connection passwords and SSH passwords/key passphrases are stored only in the operating system keyring (on Windows, Credential Manager).
- The settings file (`connections.json`) contains only names, addresses, ports, user names, SSH server addresses, key file paths, and host key fingerprints. No passwords.
- The one exception is a **connections export file**: its passwords are encrypted with your export passphrase, and never written as plaintext anywhere.
- Deleting a connection also removes its password from the keyring.
- The API key for OpenAI-compatible APIs in AI is also stored only in the keyring. See [AI assistant](09-ai.md).

## Next steps

- [Screen layout](02-layout.md)
- [Running queries](03-query.md)
