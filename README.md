# Brume

**English** · [Français](README.fr.md)

A light Mac browser with vertical tabs, **written in Rust**. It has no engine of its own to download or keep in memory: pages are drawn by WebKit, the engine built into macOS. The whole app is about 4 MB.

> **Strongly inspired by [Zen Browser](https://github.com/zen-browser/desktop).** The layout and most of the ideas (workspaces, Essentials, Glance, split view, compact mode) come from Zen. Brume is a separate project with its own code, not affiliated with Zen. If you want the original, with the Firefox engine and on Windows and Linux too, [get Zen](https://zen-browser.app).

<img src="screenshots/browser.jpg" alt="Brume with its vertical tabs on the left and a web page on the right" width="800">

## Features

- **Vertical tabs** with workspaces, Essentials, pinned tabs and folders
- **Your layout**: tabs on the left, on the right or on top, a sidebar with only icons, and settings for tab height, spacing and corners. Right-click a tab for **compact mode** or icons only
- **Any color you want** for each workspace, from a color wheel or picked from the screen, with a second one for a gradient
- **Split view** (up to 4 pages): drag a tab onto the page to split, drag a page by its top handle to move it or take it out
- **Glance** previews of links
- **Downloads** in a small list you can drag files from, straight onto a page
- **History and cookies you clear your way**: a period, before or after a date, or only the cookies of sites you rarely use
- **Extensions** made for Chrome and Firefox, added from the Chrome Web Store with one click ([which ones work](#extensions))
- **Ad and tracker blocker** built in
- **Unused tabs go to sleep** to free memory
- **Import from Zen**: workspaces, tabs, bookmarks, history, matching settings and extensions
- **Apple Passwords** offered in sign-in fields
- **Private windows**, picture in picture, light and dark themes
- **Updates** from inside the app

## Brume and Zen compared

Measured on 22 December 2026 on the same MacBook (Apple M4, 16 GB, macOS 27.3), with Brume 0.4.0 (0.5.0 for the size) and Zen 1.26b, each with a new profile and default settings:

| | Brume | Zen |
|---|---|---|
| Memory, no page open | **35 MB** | 1.1 GB |
| Memory, one simple page | **95 MB** | 1.1 GB |
| Memory, 19 real sites open | **2.3 GB** | 7.9 GB |
| Start until a page is on screen | **0.52 s** | 1.43 s |
| [Speedometer 3.1](https://browserbench.org/Speedometer3.1/) (higher is better) | **57.4** | 48.7 |
| Size of the app | **4 MB** | 601 MB |
| Engine | WebKit, part of macOS | Gecko (Firefox), included |
| Systems | macOS | **macOS, Windows, Linux** |
| Extensions | Some of Chrome's and Firefox's | **All of Firefox's** |
| Sync between devices | No | **Yes** |

After 12 minutes in the background, Brume had put most of the 19 tabs to sleep and used about 0.5 GB. That was not measured for Zen.

<details>
<summary>How it was measured, and what to keep in mind</summary>

- Memory is the sum of macOS's `footprint` for the browser and all its helper processes, 30 seconds after the last site opened. The 19 sites include YouTube, Reddit, the BBC, GitHub, Wikipedia and Amazon. They were opened three times in Brume (2.1, 2.3 and 2.9 GB) and twice in Zen (7.4 and 8.3 GB).
- Brume blocks ads by default and a new Zen profile has no ad blocker, which explains part of the gap. With uBlock Origin in Zen, it would be smaller.
- Start time is the median of 10 starts, after one that is not counted. Speedometer is the median of 3 runs, from a copy on the same Mac.
- The processor time needed to open the 19 sites varied too much between runs to name a winner.
- Another Zen and another Brume were open during the tests, and the Mac was on battery. This is one Mac, tested by Brume's author: your numbers will differ.

</details>

## Requirements

- macOS 15.4 or later
- A Mac with Apple silicon (M1 or later). On Intel, [build it from source](#build-from-source); that is untested.

## Install

### Option 1: one command (easiest)

Open Terminal and paste:

```bash
curl -fsSL https://raw.githubusercontent.com/MufinKing/Brume/main/install.sh | sh
```

It downloads the latest release, checks its signature and puts Brume in Applications. You can [read the script](install.sh) first.

### Option 2: the disk image

1. Download [**Brume.dmg**](https://github.com/MufinKing/Brume/releases/latest/download/Brume.dmg), open it and drag Brume to Applications.
2. Open Brume. macOS says it could not verify the app, because Brume is not notarized by Apple (that needs a paid developer account). Click **Done**.
3. Open **System Settings > Privacy & Security**, scroll down and click **Open Anyway** next to Brume. This is only needed once.

## Update

Brume looks for a new version once a day and asks before installing it. To check yourself, use **Brume > Check for Updates…**. Your tabs come back after the restart.

Each update is signed, and Brume refuses a package whose signature is wrong. Running the install command again also updates.

## Shortcuts

| Shortcut | Action |
|---|---|
| `⌘T` / `⌘L` | New tab or search / edit the address |
| `⌘W` / `⇧⌘T` | Close the tab / bring back the last closed one |
| `⌘S` | Compact mode |
| `⌥⌘V` / `⌥⌘U` | Split with the last used tab / take the tab out of the split |
| `⌃1` to `⌃9` | Go to a workspace |
| `⌃Tab` | Switch tabs |
| `⌥⌘P` | Fill in a password |
| `⇧⌘P` | Picture in picture |
| `⇧⌘D` / `⌘D` | Pin the tab / bookmark the page |
| `⌥`-click a link | Glance preview |
| `⌘`-click a link | Open in a background tab |
| `⌘J` | Downloads page |
| `⇧⌘⌫` | Clear a period of the history |
| Right-click a tab | Compact mode, icons only and more |
| Drag a tab onto the page | Split view |
| Drag a split page's handle onto the tabs | Take it out of the split |
| Drag a file from the downloads list | Drop it on a page or in Finder |
| Drag a tab to the top | Essentials |

## Extensions

Open **Extensions > Open store**, pick an extension in the Chrome Web Store and press **Add to Brume**. You can also add an `.xpi`, `.crx` or `.zip` file.

WebKit does not have everything Chrome and Firefox offer, so some extensions do not work or only in part:

| Extension | In Brume |
|---|---|
| Dark Reader, uBlock Origin Lite, Indie Wiki Buddy | Work |
| Privacy Badger, Decentraleyes, Ambient Light for YouTube | Work with their Chrome version |
| Bitwarden | Works up to the login screen; not tested signed in |
| uBlock Origin | Loads but cannot block. Use uBlock Origin Lite |
| Return YouTube Dislike | Does not work on YouTube |
| iCloud Passwords | Does not work. Brume offers the same passwords itself |

Extensions added this way do not update themselves.

## Limitations

- No passkeys. Apple only allows them in browsers it has approved, which needs a paid developer account. Brume tells websites so, and they can offer another way to sign in. An experimental option in Settings, off by default, signs in with a passkey kept on your phone by scanning a QR code. It cannot create passkeys, and its phone connection has had no independent security review.
- No web notifications.
- No automatic translation, bookmarks side panel or sync between devices.
- Some Firefox and Chrome extensions do not work (see above).
- Few people have used Brume so far. Keep another browser at hand.

## Privacy

- No account, no analytics. Tabs, history, bookmarks and settings stay on your Mac, in `~/Library/Application Support/Brume`.
- Once a day, Brume asks GitHub for the latest version. You can turn that off in Settings.
- What you search for goes to the search engine you chose. Search suggestions are off by default, since they send what you type.
- Adding an extension from the store downloads it from Google.
- **History > Clear History** deletes the last hour, day, week or four weeks, everything, or any period you choose.
- **History > Clear Cookies…** lists the sites you rarely visit and clears their cookies and data. Sites you visit often, bookmarked, pinned or open in a tab are left alone, and so are those you mark **Always keep**.

## Build from source

You need [Rust](https://rustup.rs) and Apple's command line tools (`xcode-select --install`).

```bash
git clone https://github.com/MufinKing/Brume.git
cd Brume
./build.sh        # makes dist/Brume.app
cargo test
```

`./release.sh` makes the files of a release. [CHANGELOG.md](CHANGELOG.md) lists what changed.

<details>
<summary>How blocking extensions run on WebKit</summary>

The older way for an extension to block stops every request and asks the extension what to do. WebKit does not offer it, and Chrome dropped it too. The newer one, `declarativeNetRequest`, hands the browser a list of rules in advance.

Some extensions that use rules also need small parts of Chrome's interface that WebKit lacks. For those, Brume unpacks its own copy and adds [`assets/ext-compat.js`](assets/ext-compat.js) ahead of the extension's code. The package you added is not changed.

</details>

## Disclaimer

This is an unofficial, personal project, not affiliated with Zen Browser, Mozilla, Apple or Google. Names and trademarks belong to their owners. It comes without any warranty: use it at your own risk.

## License

[MIT](LICENSE). The page in the screenshot is from [Wikipedia](https://en.wikipedia.org/wiki/Fog), under CC BY-SA 4.0.
