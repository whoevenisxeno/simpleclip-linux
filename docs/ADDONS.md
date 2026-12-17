# Making a SimpleClip add-on

An add-on is a folder with a `manifest.json` and a Linux program. It can be
written in any language that builds a program (or a script with a `#!` line).
SimpleClip does not need to change or be released again for a new add-on.

Start by copying [`addons/hello`](../addons/hello).

> An add-on is an ordinary program. It runs with the same access to the PC as
> the person using it. There is no sandbox. Only publish and install add-ons
> whose code you trust.

## The manifest

```json
{
  "name": "hello",
  "version": "1.0.0",
  "title": "Hello",
  "about": "One line shown in Settings > Add-ons.",
  "exe": "sc-hello",
  "min_app": "7.7.0",
  "background": false,
  "buttons": [{ "id": "greet", "label": "Say hello", "place": "clip", "icon": "text" }],
  "settings": []
}
```

`name` is 1 to 32 of `a-z 0-9 -`. `exe` is a bare file name, and the file must be executable. Fields and setting
kinds that an app does not know are ignored, so a newer add-on still loads in an
older app. Set `min_app` when you really need something newer.

## What you can plug into

| Place | Where it shows | Since |
|---|---|---|
| `home` | a button on Home | 7.0.0 |
| `clips` | a floating button in Clips | 7.1.0 |
| `clip` | a button on a clip | 7.2.0 |
| `sidebar` | an entry under Clips, with a page of your own | 7.7.0 |
| `edited` | a button on the prompt after a clip is edited | 8.8.0 |

Plus:

- `"background": true` runs your program with `--parent <pid> --dir <folder>`
  while SimpleClip's service runs. Exit when that process ends.
- `settings` draws controls in your card: `toggle`, `choice`, `number`, `text`
  and `place`. Read the values from `settings.json` in your folder.
- `ask` on a button asks for text first.
- `--uninstall` is run before your folder is deleted. Remove anything you made
  elsewhere.

## Buttons

SimpleClip runs your program with:

```
--button <id> [--clip <path>] [--clips <folder>] [--also <folder>]... [--set key=value]...
```

A `clip` button with `"multi": true` also works on several clips picked in
Clips: each arrives as its own `--clip`, up to 80.

Print one line of JSON and exit: `{"toast":"text"}`, `{"error":"text"}`,
`{"open":"path to a clip"}` or `{}`. `"wait"` on the button gives it longer than
15 seconds, up to 900.

SimpleClip reads your output until it closes. If you start another process that
stays running, first stop it inheriting your output handle, or the button hangs.

An `edited` button is only shown if you want it. After an edit, SimpleClip runs
your program with `--button <id> --ask`: print `{"offer":true}` to show it, or
`{}` not to. Answer within 5 seconds and don't open anything. When it is pressed
it runs like a `clip` button.

## What SimpleClip tells you

Set for every button and page (7.7.0 and later):

| Variable | Value |
|---|---|
| `SC_ADDON_API` | `2` |
| `SC_APP_VERSION` | such as `7.7.0` |
| `SC_CLIPS` | the clip folders, separated by `:` |
| `SC_THEME` | JSON colours as `#rrggbb`: `dark` (true or false), `bg`, `sidebar`, `card`, `card_hi`, `line`, `text`, `text_2`, `text_3`, `accent`, `green`, `red`, `orange` |

SimpleClip's own folder is added to `PATH`, so `sc` is available.

## What you can ask SimpleClip to do

Write a file into the `host` folder inside your add-on's folder (create it).
Write to a `.tmp` name first, then rename to `.json`, so a half written file is
never read.

| Request | Does |
|---|---|
| `{"do":"toast","text":"Done","warn":false}` | shows a message |
| `{"do":"play","path":"/home/.../clip.mp4"}` | plays a clip or screenshot |
| `{"do":"rescan"}` | looks for new clips |
| `{"do":"edit","path":"..."}` | opens a clip in the editor |
| `{"do":"details","path":"..."}` | opens a clip's details |
| `{"do":"compress","path":"..."}` | opens Compress for Discord |
| `{"do":"annotate","path":"...","note":"...","tags":[{"name":"Clutch","color":[48,209,88]}],"game":"Valorant","from":"Marco"}` | gives a clip a note, bookmarks, a game and where it came from (shown as "From Marco" in its details), each only where it has none yet |
| `{"do":"open-page"}` | opens your sidebar page |
| `{"do":"back"}` | returns to the screen the person was on before your page opened |

The app reads these while it is open. Requests older than 30 seconds are
dropped, unknown ones are ignored, and text is cut at 200 characters.

To show a status line in your card, and a short badge beside your sidebar entry,
write `status.json`: `{"line":"Open","updated":<unix seconds>}`. Refresh it at
least every 8 seconds or it disappears. The badge shows the first 8 characters.

### Other things you can use

- **The service:** `sc save`, `sc screenshot`, `sc status` and the rest, or
  the socket `$XDG_RUNTIME_DIR/simpleclip/simpleclip.sock` with one JSON message per
  line.
- **New clips:** `saves.json` in the add-ons folder lists the latest saves.
- **Tags on clips:** write a JSON file `{"path":"...","tag":"..."}` into the
  `clip-tags` folder beside the add-on folders.

## A page of your own

Add a button with `"place": "sidebar"`. It gets an entry under Clips. Wayland
does not let one program put its window inside another's, so on Linux the page
is your own window: when someone opens the entry, SimpleClip runs the button
the ordinary way,

```
<your exe> --button <id> --clips <folder>...
```

and your program opens its window, or brings up the one that is already open
and exits. SimpleClip's page area says where the page is. Draw whatever you
like, with any toolkit.

Rules for a good page:

- Only one window at a time. A second run should hand over to the first (a lock
  file or a socket in `$XDG_RUNTIME_DIR` works) and exit at once.
- Keep running when your window is closed if you have connections or jobs
  going, and say so in `status.json`.
- Exit when SimpleClip's service is gone, if you started with `--parent`.
- Use `SC_THEME` so the page matches.

Your other buttons are run the ordinary way too (there is no `--hosted` on
Linux): if a button's work belongs in your page, hand it to the open window.
Older apps ignore `sidebar` and show your `home` button.

[`addons/share`](../addons/share) is a full example.

## What still needs a change to SimpleClip

Drawing inside the built-in screens (Home, Clips, the editor, Settings) beyond
the places above, and changing how recording works.

## Packaging and publishing

The package is a zip with `manifest.json` and the program at its top level. The
shop lists what is in `catalog.json` on this repository's `addons` branch, and
checks each download's SHA-256. See `packaging/addons/build.py`, which builds
and packs every add-on (the ones in this workspace and `addons/share`, which has
its own), and `publish.py`, which puts them on the `addons` branch.

To try one without publishing, unpack it into
`~/.local/share/simpleclip/addons/<name>/`.
