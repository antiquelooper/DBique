# Getting started

DBique is a desktop database client that lets you work with MySQL, PostgreSQL, SQLite, MongoDB, and Redis in one window. This page covers installation and creating your first connection.

## Installation

Download the file for your operating system from the GitHub Releases page.

| Operating system                         | File                                       | Description                                                                                                 |
| ---------------------------------------- | ------------------------------------------ | ----------------------------------------------------------------------------------------------------------- |
| Windows 10/11 (64-bit)                   | `DBique_<version>_x64-setup.exe` or `.msi` | The installer. Afterwards start DBique from the Start menu or a shortcut.                                   |
| macOS 11 or later (Apple Silicon, Intel) | `DBique_<version>_universal.dmg`           | Open it and drag DBique into the Applications folder.                                                       |
| Linux (x86_64)                           | `.AppImage`, `.deb`, `.rpm`                | Make the AppImage executable with `chmod +x`, then run it. Install `.deb`/`.rpm` with your package manager. |

- The downloads are not code-signed yet, so the operating system warns once. On Windows, click **More info › Run anyway** in the SmartScreen window. On macOS, when it says the developer cannot be verified, click **Open Anyway** at the bottom of **System Settings › Privacy & Security**.
- The Windows installer (`setup.exe`) is one window: pick the install folder and the desktop shortcut, then click **Install**. DBique opens when it is done. The installer follows Windows' display language (Korean or English).
- To remove DBique, pick it in Windows **Settings › Apps** (or Uninstall a program in Control Panel). Unless **Also delete connections and settings** is checked, connections and settings stay, and a new install picks them up. Saved passwords stay in Windows Credential Manager.
- On Windows, DBique uses WebView2 for rendering. WebView2 is included with Windows 11. On Windows 10, if the app does not open or shows a blank window, install Microsoft's WebView2 runtime.
- On Linux, saving passwords needs a secret service such as GNOME Keyring or KWallet to be running.
- The macOS and Linux builds are experimental (not yet tried much on real machines).
- Only one DBique runs at a time. Starting it again brings the open window to the front.
- The minimum window size is 800 × 500.

## Updates

- An installed DBique checks GitHub Releases for a newer version 5 seconds after it starts, and then every hour until it finds one. If the check fails (for example, when offline), nothing is shown.
- When there is a newer version, it is downloaded in the background and its signature is verified. There is no notification while it downloads. When it is ready, a `DBique X.Y.Z is ready to install` notification with a **Restart** button appears once, and a green download-arrow **Update** button with a dot appears at the bottom right end of the sidebar. The button stays after you close the notification; hover over it to see the version it will install. Either one installs the new version and restarts DBique. If a query is running or a tab has unapplied edits, DBique first asks, saying what would be lost. If the install fails, an `Update failed` error notification appears and the current version stays. Open tabs come back after the restart unless **Restore tabs on startup** in [Settings](10-settings.md) is **Never**. On the first start of the new version, an `Updated to DBique X.Y.Z` notification appears; **What's new** opens that version's release notes.
- To check yourself, click **Check for updates** in the **About** section of [Settings](10-settings.md). If you already have the newest version, it says `Up to date`.
- On Windows the installer runs quietly, with no window. `.deb`/`.rpm` installs on Linux may ask for an administrator password.

## Creating your first connection

When there are no connections, the sidebar shows `No connections yet.` and a **New connection** button. You can also create one with the `+` button (**New connection**) on the `Connections` row at the top of the sidebar.

1. Click **New connection**.
2. Fill in the fields using the table below.
3. Click **Test** at the bottom left of the dialog to check that the connection works. The result appears next to the button: `Connection succeeded.` on success, the reason on failure.
4. Click **Save**. The connection then appears in the sidebar.

### Fields

The connection dialog has a list of three sections on the left, **General**, **SSH**, and **Options**, and the one you pick is shown on the right. The dialog keeps its size when you change section or field, and only the right side scrolls if its content is long. A small dot next to a section's name in the list means something in it is on: the SSH tunnel, or Production or Read-only. **General** has the five engine cards (MySQL, PostgreSQL, SQLite, MongoDB, Redis) at the top and the connection fields. **SSH** has the switch for the SSH tunnel and the SSH fields. **Options** has three switches, **Production**, **Read-only**, and **Record query history**, each with a one-line explanation. At the bottom are **Test** and its result on the left, and **Cancel** and **Save** on the right. If a required field in another section is empty when you click Test or Save, that section opens and the field shows a message. The table below lists the connection fields.

| Field                         | Description                                                                                                                                                                                                                                                                                                                                                                                          |
| ----------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Name                          | The name shown in the sidebar. Required. Example: `orders-primary`                                                                                                                                                                                                                                                                                                                                   |
| Folder                        | The folder to put the connection in. The default is `(root)` (outside any folder).                                                                                                                                                                                                                                                                                                                   |
| Engine                        | Choose one of the five engine cards (MySQL, PostgreSQL, SQLite, MongoDB, Redis). Choosing one resets the port to its default (3306, 5432, 27017, 6379). A port you typed yourself is left alone. SQLite asks for a database file instead of a server: see [SQLite](12-sqlite.md). For PostgreSQL, see [PostgreSQL](13-postgres.md).                                                                  |
| Host / Port                   | The server address and port. The default host is `127.0.0.1`.                                                                                                                                                                                                                                                                                                                                        |
| Username                      | The user name. For Redis, enter one only when you use ACL users; it may be left empty.                                                                                                                                                                                                                                                                                                               |
| Password                      | The password. Leave it empty to connect without a password.                                                                                                                                                                                                                                                                                                                                          |
| Database                      | The default target. Optional. For MySQL it is the default schema, for PostgreSQL the database to connect to first (blank means the one named after the user), for MongoDB the default database, and for Redis the DB number (a number, e.g. `0`).                                                                                                                                                    |
| Auth database                 | Shown for MongoDB only. The database the user was created in (`authSource`). Empty means `admin`. If you created the user in a database other than `admin`, enter that name.                                                                                                                                                                                                                         |
| Use TLS                       | When on, connects over TLS (encrypted). The server must support TLS.                                                                                                                                                                                                                                                                                                                                 |
| CA certificate                | Shown when TLS is on. Choose the PEM file of the CA that signed the server certificate with **Choose…**. Needed for servers whose CA is not among the default trusted roots, such as a company CA. Empty means the default roots verify the server. Only the file's path is saved; it is read when connecting. A missing file or one that holds no PEM certificate gives an error before connecting. |
| Skip certificate verification | Shown when TLS is on. Off by default. When on, neither the server certificate nor its host name is verified. The connection is still encrypted, but another server sitting in between would go unnoticed, so use it only for test servers. When on, the CA certificate is not used.                                                                                                                  |
| SRV record (mongodb+srv)      | Shown for MongoDB only. See the explanation below.                                                                                                                                                                                                                                                                                                                                                   |
| Production / Read-only        | Switches in the **Options** section. A marker that protects production servers, and a write restriction. See "Production protection" below.                                                                                                                                                                                                                                                          |

### MongoDB SRV (Atlas and similar)

For services whose cluster address starts with `mongodb+srv://` (for example MongoDB Atlas), turn on **SRV record (mongodb+srv)**.

- In Host, enter only the cluster host name. Example: `cluster0.example.net`
- With SRV on, the port is not used.
- MongoDB logins are authenticated against the `admin` database.

### When does the connection happen?

DBique does not connect when you save or click Test, but the first time you expand a connection or run a query. If the server does not respond within 10 seconds, the attempt counts as failed. When a connection fails, the error appears at that spot in the sidebar or in the results area. For fixes, see Troubleshooting in [Shortcuts and tips](11-tips.md).

### Editing, duplicating and deleting a connection

- Edit: right-click the connection and choose **Edit**.
- When editing, leaving Password empty keeps the stored password. To remove the password, check **Clear stored password**.
- Duplicate: right-click the connection and choose **Duplicate**. A `name (copy)` connection with the same settings and stored passwords (including the SSH password or key passphrase) appears right below the original, and its edit dialog opens. Cancelling the dialog keeps the copy.
- Delete: choose **Delete** from the right-click menu; a confirmation appears. The connection and its stored password are deleted together.

## Organizing with folders

If you have many connections you can group them in folders. Folders can be nested to as many levels as you like.

1. Click the folder button (**New folder**) at the top of the sidebar. To create one inside an existing folder, right-click that folder and choose **New folder**.
2. Enter a **Name** and, if needed, choose the parent folder in **Parent**.
3. Right-click a folder and choose **New connection** to create a connection inside it.

Things to remember:

- Rename a folder with **Rename** in the right-click menu. Changing **Parent** in the same dialog moves the folder elsewhere. A folder cannot be moved into itself or into one of its own subfolders.
- To move a connection to another folder, change **Folder** in the connection's edit dialog. There is no drag-and-drop.
- A folder can be deleted only when it is empty. If it contains items you get the message `Folder is not empty; move or delete its items first`.
- In the sidebar, folders come first, then connections sorted by name. Folders start out expanded.

## Production protection

To keep you from touching a production server by accident, you can turn on two options per connection. They are the switches in the **Options** section of the connection dialog.

| Option         | When on                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                             |
| -------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Production** | A soft red `PROD` tag appears on the connection's sidebar row, in the editor card header, in the header of the AI's Run card, and in confirmation dialogs, and the connection's query tabs get a small red dot on the engine icon (the tabs themselves do not turn red). A confirmation dialog appears before any **write statement** is run (MySQL `INSERT`/`UPDATE`/`DROP` etc., MongoDB `insert`/`update`/`drop` etc., Redis `SET`/`DEL` etc.). Statements that only read are not confirmed. Writes from menus and panels (delete, rename, import, restore, kill, etc.) keep their own confirmation dialog, which then starts with a red production warning and has a red confirm button; no second dialog appears. Redis **Monitor** will not open. A panel's auto-refresh cannot be set shorter than 10 seconds. [Query history](03-query.md) is not recorded. |
| **Read-only**  | **Writes are refused** no matter how the app issues the request (`"name" is a read-only connection: writes are refused`). This applies not only to query tabs but also to the write items in menus (dropping a table, editing a key, and so on), which end with the same message. So the write items of menus and the **Edit** button of Table info are not hidden but dimmed and disabled. For MySQL the session is started in `READ ONLY` transaction mode, so the server refuses writes as well.                                                                                                                                                                                                                                                                                                                                                                 |

- The two are switched independently. For a production server, turning both on is the safest.
- Whether a statement is a write is decided by reading the statement. Unknown commands are treated as writes, so you may see the confirmation more often than strictly necessary.
- In the editor card header, the `RO` marker means read-only and the `SSH` marker means the connection goes through an SSH tunnel. The sidebar shows only the `PROD` marker.

## SSH tunnel

If the database sits behind an SSH server (a bastion), open the **SSH** section of the connection dialog and turn on **Connect through an SSH tunnel**. Host in the connection fields then becomes **DB host**: the database's address **as seen from the SSH server** (for example `mysql` or `10.0.0.5`), or `127.0.0.1` when the database runs on the SSH server. The SSH user and password are the SSH server's account; the username and password in the connection fields are the database's.

If Host already holds a server address when you turn the tunnel on, that address moves to SSH host and DB host becomes `127.0.0.1`, so you do not type the same address twice. Turning the tunnel off restores it; the SSH fields stay, dimmed, and are used again when you turn it back on.

| Field                  | Description                                                                                                                                                                                                                                                    |
| ---------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| SSH host / port / user | The SSH server address (default port 22) and the login user.                                                                                                                                                                                                   |
| Login                  | Either **Password** (the SSH password) or **Private key** (choose the key file with **Choose…**, and enter the Key passphrase if the key is protected by one). Only the key file's path is stored, not the key's contents.                                     |
| Host key: Verify       | When on (the default), the server's host key fingerprint (`SHA256:…`) is shown on the first connection and you must click **Trust** to connect. The fingerprint is saved with the connection, and later the connection is refused if the server's key differs. |

- The tunnel opens on the first connection and closes when you close or edit the connection. **Test** goes through the tunnel too.
- The SSH password and key passphrase are stored only in the operating system keyring, like the connection password.
- While a tunnel is in use, TLS and SRV (mongodb+srv) cannot be used (the tunnel encrypts the leg up to the SSH server).
- The error saying the host key changed (`The SSH host key of … changed`) means the server was reinstalled or someone is intercepting the connection. Clear it with **Forget** and trust it again only when you are sure.
- If the SSH server does not answer the login within 10 seconds after the key exchange, the attempt ends with `Timed out logging in to the SSH server …`.

## Exporting and importing connections

Use the `…` button on the `Connections` row at the top of the sidebar. When there are no connections, an **Import connections…** button is also shown.

- **Export connections…**: first asks twice for an export **passphrase** (at least 8 characters). Then it writes the folders and all connections to a JSON file (`{"dbique": 1, …}`) that you choose in a save dialog. The saved **database passwords, SSH passwords, and key passphrases are included, but encrypted with the passphrase you typed** (PBKDF2 + ChaCha20-Poly1305), so they cannot be read without it. DBique stores the passphrase nowhere, so if you forget it the passwords in the file cannot be recovered. For SSH keys only the file path is included, and the AI API key is never exported.
- **Import connections…**: after you choose a file, a preview appears first (the number of new connections, a list of names and addresses, and the number of folders to be created). A connection with the same name, host, and port (for SQLite: the same name and file) that already exists is **skipped** (`already exists`). Only connections that existed before the import count, so entries of the file that share name, host, and port are all imported. Nothing is added until you click **Import**; the folder structure is recreated (a folder with the same name is reused). Every item gets a new ID.
- If the file has saved passwords, the preview shows a **Passphrase** field. Enter the passphrase you typed when exporting and click **Import**, and the passwords of the newly added connections are saved in the operating system keyring. The passwords of skipped connections are not touched. If the passphrase is wrong, nothing is added and the dialog shows an error so you can try again. If you do not know the passphrase, **leave the field empty** and the connections are imported without passwords.
- If a connection's server in the file (host, port, user, TLS settings, SSH settings, and so on) is no longer the one it had when exported (the file may have been edited on the way), that connection is imported without its password and a notice says how many. That notice stays until you dismiss it. Check that such a connection points at the right server before you enter a password.
- A connection imported without a password needs it entered before connecting: edit the connection and type the password (the password field says `Not set`).
- If the file is not a DBique file or its folders are inconsistent, nothing is added and the reason is shown.

## Where are passwords stored?

- Connection passwords and SSH passwords/key passphrases are stored only in the operating system's secure storage (the keyring). On Windows this is Credential Manager.
- The settings file that holds connection information (`connections.json`) contains only names, addresses, ports, user names, SSH server addresses, key file paths, and host key fingerprints. Passwords are not in it.
- The one exception is a **connections export file**: it includes passwords, but encrypted with the passphrase you typed when exporting, and they are never written as plaintext anywhere (see "Exporting and importing connections" above).
- Deleting a connection also removes its password from the keyring.
- The API key used for OpenAI-compatible APIs in AI is also stored only in the keyring. See [AI assistant](09-ai.md) for details.

## Next steps

- To learn what the screen looks like, see [Screen layout](02-layout.md)
- To try running a query, see [Running queries](03-query.md)
