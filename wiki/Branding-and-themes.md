Give the server your own name, logo and colors. The name is a setting; the logo and themes are changed in Server → Appearance, by a role that holds the Appearance area.

## Name your server

Set the server name in Server → General (`server.name`, default "TruckBed"), then restart. It shows in the app beside the logo, on the sign-in page and in the browser tab, and in emails, invites and authenticator apps.

## Use your own logo

In Server → Appearance, under **Logo**, choose **Upload a logo**. It replaces TruckBed's mark in the app and on the sign-in page, and the page previews it on a dark and a light theme.

- PNG, JPEG or WebP, up to 1 MiB. The file's content decides, not its name; SVG isn't accepted.
- A transparent background looks right on every theme.
- A larger picture is scaled down to fit 1024 × 256 pixels, keeping its shape.
- Anyone who can reach the server can fetch the logo, since the sign-in page shows it.
- Open apps of signed-in people pick up a new logo without a reload; the sign-in page shows it at its next load.

**Remove logo** brings TruckBed's mark back.

## What keeps TruckBed's name

- The About page keeps TruckBed's name and notices.
- First-run setup keeps TruckBed's name.
- The browser tab's icon and the installed app's icon aren't replaced by your logo.

## Built-in themes

- **TruckBed Dark:** the default.
- **Light:** the light theme.
- **Midnight:** dark, with a true black background.
- **Aurora:** dark and animated: the background behind the page moves slowly. It stays still on TVs and where the device asks for less motion.

## Make a custom theme

In Server → Appearance, under **Custom themes**, choose **New theme**. Give it a name, start from an existing theme and change its colors; a preview follows every change.

- A theme changes colors only: background and surfaces, text, accent and status colors.
- The accent has two colors: one for fills such as buttons and progress bars, and one for accent text, icons and the focus ring.
- You get a warning for each color that is hard to read. The theme can still be saved, unless the main text has less than 3:1 contrast on the background or a surface.
- Custom themes are shared by the whole server and can be offered to roles like the built-in ones. A server keeps at most 50.

Deleting a custom theme puts anyone wearing it back on the server's theme, and a server wearing it on the default theme.

## Choose the server's theme

In Server → Appearance, under **Server theme**, pick one. Sign-in and other signed-out pages wear it, and so does everyone who hasn't chosen a theme of their own.

**Match this device** takes a pair instead, one dark and one light theme, and follows the device's light or dark setting.

Themes are kept in the database, not in `truckbed.toml`. Open apps pick up a change without a reload.

## Let people pick their own theme

This is set per role, in Server → Roles, under **Themes**:

- **Users choose their own theme** off: they see the server's theme.
- On, with **Any theme, including ones added later**, or **Only these themes**.

People whose role allows it choose in My settings → Display.
