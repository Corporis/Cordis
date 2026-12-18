# Using Cordis

## Connect to a private SSH server through Cloudflare

1. Create a Cloudflare Tunnel for the server. Run the connector installation command from the Cloudflare dashboard **on the private server**. Wait for the connector to become healthy.
2. Add a published application route for a hostname in your Cloudflare zone, such as `ssh.example.com`. Choose **SSH** and point it at `localhost:22` on the connector machine, or the port where its SSH server listens. [Cloudflare tunnel setup](https://developers.cloudflare.com/cloudflare-one/networks/connectors/cloudflare-tunnel/get-started/create-remote-tunnel/)
3. On the **outside computer**, open **Host → Connect via Tunnel… → Add Tunnel Host…**. Enter the published hostname and SSH username, choose the SSH credentials and save. Select the saved entry under **Connect via Tunnel…**. When Cloudflare Access guards the hostname, complete its sign-in when prompted.

## Quick Terminal (macOS)

Press **Control + `** to show the workspace window at the top of the display
under the pointer, whichever screen that window was on. Press it again and the
window goes back to its previous size, position, and visibility. The two
sizes are remembered apart, and the terminal is laid out again for whichever
one is showing, so it fills that window. The Dock and
the menu-bar icon open the window there; only the shortcut summons it onto the
pointer's display. Hiding keeps terminals and splits running. The shortcut
works while another app is active and can be changed under **Settings → Key
Bindings → Toggle Quick Terminal** (two bindings are supported). A click on
the menu-bar icon brings the main window in front of whatever app is; a
right-click offers Show Main Window, Settings… and Quit Cordis. **Settings → General
→ When the Window Closes** chooses what the close button does. Quit ends
Cordis, and still asks when a terminal is live. Hide keeps the sessions,
removes the Dock icon, and leaves the menu-bar icon.

**Settings → General → Quick Terminal** controls the menu-bar button and global
hotkey, plus automatic hiding when switching apps. Turn off **Hide When
Another App Is Active** to keep the summoned window up until the shortcut closes it.
**Keep Window on Top** applies while the window is in its ordinary place.
Shortcut registration conflicts appear in General settings; choose another
combination there rather than changing another app.

On Windows, **Control + `** shows the same workspace at the top of the
monitor under the pointer. The shortcut also restores the ordinary window
frame and visibility. **Hide Cordis** keeps sessions running and leaves an
icon in the system tray. Right-click it for **Show Main Window** and **Quit
Cordis**. **Ctrl+Shift+C/V** copies and pastes in the terminal.

Windows stores saved credentials in the current user's local app data,
encrypted with Windows DPAPI. The Files inspector browses local drives
directly and uses SFTP for files on SSH hosts.
