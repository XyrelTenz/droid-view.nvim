# droid-view.nvim

A live, interactive Android emulator in a panel beside your code.

## Preview

### Emulator beside your code

![The emulator panel on the left of a Dart file in Neovim](previews/preview-4.png)

### Starting an emulator

| 1. Pick an emulator | 2. Quick or cold boot | 3. Wait, hide or cancel |
| :---: | :---: | :---: |
| ![Picker listing the available emulators](previews/preview-1.png) | ![Choice between a quick boot and a cold boot](previews/preview-2.png) | ![Popup showing the boot progress](previews/preview-3.png) |

## How it works

```
Neovim (Lua) ── msgpack-RPC ── droidviewd (Rust) ── gRPC ── Android emulator (headless)
     │                              │                             │
     └ placeholder cells            └─ shared memory ◄── frames ──┘
                  ▼                          ▼
                Ghostty / Kitty paints the frames over the cells
```

- Uses the AVDs from `flutter emulators`; no scrcpy, adb or FFmpeg involved.
- The emulator scales each frame to the window and writes it to shared memory. The daemon hands it
  to the terminal through the Kitty graphics protocol (`t=s`), always showing the newest frame.
- Neovim draws Unicode placeholders, so floats, splits and tabs cover and move the picture correctly.
- Everything heavy runs in the daemon; Neovim relays one ~100-byte command per frame.

## Requirements

- Linux, Neovim 0.13+, `termguicolors`
- Ghostty or Kitty, running locally and not inside tmux or Zellij
- Android SDK with the emulator and at least one AVD, `$ANDROID_HOME` set
- Rust 1.88+ to build; Flutter is optional

## Installation

### lazy.nvim

```lua
{
  "XyrelTenz/droid-view.nvim",
  build = "./build.sh",
  cmd = { "DroidOpen", "DroidToggle" },
  keys = { { "<leader>Ae", "<cmd>DroidToggle<cr>", desc = "Android: Emulator" } },
  opts = {},
}
```

### Manual

Clone the plugin into Neovim's package directory and build the daemon:

```sh
git clone https://github.com/XyrelTenz/droid-view.nvim \
  ~/.local/share/nvim/site/pack/plugins/start/droid-view.nvim
cd ~/.local/share/nvim/site/pack/plugins/start/droid-view.nvim
./build.sh
```

Then, in your `init.lua`:

```lua
require("droidview").setup({})
vim.keymap.set("n", "<leader>Ae", "<cmd>DroidToggle<cr>", { desc = "Android: Emulator" })
```

To update, run `git pull && ./build.sh` in the same directory.

Run `:checkhealth droidview` if something is off.

## Use

| Command | |
| --- | --- |
| `:DroidOpen [avd]` | Show an emulator, booting it if needed. Without a name: the running one, or a picker |
| `:DroidOpen! [avd]` | The same, with a cold boot and no question about it |
| `:DroidToggle` | Show or hide the panel. A hidden emulator keeps running, so it returns at once |
| `:DroidClose` | Close the panel and shut the emulator down, or cancel its launch |
| `:DroidRotate` | Switch between portrait and landscape |
| `:DroidKey {button}` | `back`, `home`, `recents`, `power`, `volume_up`, `volume_down`, `enter` |

**Starting**: you choose between a quick boot (resume the saved state) and a cold boot. A popup then
shows the progress: `q` hides it while the boot goes on, `x` cancels. The panel opens once Android is
ready, and leaves the cursor where it is if you had gone back to work.

**Panel**: on the left or right it takes the full height of the editor, and the tabline and global
statusline end beside it. Drag its inner edge to resize it. When the editor is resized or zoomed, the
panel fits itself to the device again.

**Buttons**: hide and close at the top right; Back, Home, Recents and Power below the picture. They
turn green while your keys go to the phone. `type`, `rotate`, `volume_down` and `volume_up` can be
added through `header` and `footer`.

**Mouse**: click, drag and scroll as on a phone. Right click is Back, middle click is Home.

**Keyboard**: click the screen or press `i` to type, `<C-\><C-n>` to stop, as in a terminal buffer.
While typing, `<Esc>` is Back and pasting works. Otherwise `q` hides, `Q` closes, `r` reloads, `R` rotates,
`<BS>` is Back, `gh` Home and `gr` Recents.

The emulator is an ordinary device to Flutter: `flutter run` and hot reload work, and
`require("droidview").serial` holds its id for `flutter run -d`.

## Options

Defaults; pass only what you change.

```lua
require("droidview").setup({
  avd = nil,                 -- AVD to open by default
  max_fps = 60,              -- 0: unlimited
  window = {
    layout = "right",        -- right, left, top, bottom, float
    size = 0.35,             -- fraction of the editor taken, unless `fit` decides
    fit = true,              -- match the width to the device
    padding = 1,             -- columns on either side of the picture in a panel
    padding_y = 1,           -- rows above and below it
    float = { width = 0.8, height = 0.85, border = "rounded" },
  },
  header = {                 -- buttons above the picture
    center = {},
    right = { "hide", "close" },
    scale = 0.7,             -- size of all icons, as a fraction of the line's height
  },
  footer = {                 -- buttons below the picture
    center = { "back", "home", "recents", "power" },
    right = {},
  },
  emulator = {
    sdk = nil,               -- default: $ANDROID_HOME
    gpu = "host",            -- `emulator -gpu` mode
    cold_boot = "ask",       -- or true / false
    on_exit = "shutdown",    -- or "keep" it running after Neovim exits
    args = {},               -- extra `emulator` arguments, e.g. { "-no-audio" }
  },
  input = {
    type_on_click = true,
    release = [[<C-\><C-n>]],
  },
  keymaps = {                -- a key, a list of keys, or false
    type = "i", hide = "q", close = "Q", reload = "r", rotate = "R",
    back = "<BS>", home = "gh", recents = "gr",
  },
  tty = nil,                 -- these three only if detection fails
  cell_size = nil,           -- { width, height } in pixels
  bin = nil,
})
```
