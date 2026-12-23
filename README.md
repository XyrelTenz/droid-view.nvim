# droid-view.nvim

A live, interactive Android emulator in a panel beside your code.

## Preview

### Emulator beside your code

![The emulator panel on the left of a Dart file in Neovim](previews/preview-4.png)

### Starting an emulator

| 1. Pick an emulator | 2. Quick or cold boot | 3. Wait, hide or cancel |
| :---: | :---: | :---: |
| ![Picker listing the available emulators](previews/preview-1.png) | ![Choice between a quick boot and a cold boot](previews/preview-2.png) | ![Popup showing the boot progress](previews/preview-3.png) |

## Architecture

![Input goes from Neovim through the daemon to the emulator; frames return through shared memory to the terminal](assets/architecture.svg)

## Requirements

- Linux, Neovim 0.13+, `termguicolors`
- Ghostty or Kitty, running locally and not inside tmux or Zellij
- Android SDK with the emulator and at least one AVD (`flutter emulators` lists them), `$ANDROID_HOME` set
- Rust 1.88+ to build; Flutter and the Android CLI are optional, see [Providers](#providers)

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

**Buttons**: Power at the top left, hide and close at the top right; Back, Home and Recents below the
picture. They turn green while your keys go to the phone. `type`, `rotate`, `volume_down` and `volume_up` can be
added through `header` and `footer`.

**Mouse**: click, drag and scroll as on a phone. Right click is Back, middle click is Home.
Neovim reports the mouse in whole cells, so a click lands at the centre of its cell. Zoomed in, that can miss a
small button: click again, and it tries another part of the cell.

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
  idle_after = 60,           -- seconds without a key, click or focus until it slows down; 0: never
  idle_fps = 5,              -- and to what
  window = {
    layout = "right",        -- right, left, top, bottom, float
    size = 0.35,             -- fraction of the editor taken, unless `fit` decides
    fit = true,              -- match the width to the device
    padding = 1,             -- columns on either side of the picture in a panel
    padding_y = 1,           -- rows above and below it
    float = { width = 0.8, height = 0.85, border = "rounded" },
  },
  header = {                 -- buttons above the picture
    left = { "power" },
    center = {},
    right = { "hide", "close" },
    gap = 6,                 -- extra columns between the buttons in `center`
    scale = 0.7,             -- size of all icons, as a fraction of the line's height
  },
  footer = {                 -- buttons below the picture
    left = {},
    center = { "back", "home", "recents" },
    right = {},
    gap = 6,
  },
  emulator = {
    provider = "flutter",    -- what starts emulators: flutter, android, avd; see below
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

### Providers

`emulator.provider` chooses what lists and starts emulators:

| | Runs | Needs |
| --- | --- | --- |
| `"flutter"` (default) | `flutter emulators --launch <avd>` | Flutter; without it, `"avd"` is used |
| `"android"` | `android emulator start <avd>` | Google's [Android CLI](https://developer.android.com/tools/agents/android-cli) |
| `"avd"` | `emulator -avd <avd>` | Only the SDK |

All three start the emulator without a window of its own, and with your `gpu` and `args`. Flutter and the
Android CLI have no options for that, so they are given a copy of the SDK made of links, in
`~/.cache/droidview`, whose `emulator` adds them. An emulator that is already running is used as it is.
