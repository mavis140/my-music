# My Music

![My Music: the song list on the phone and the row on the radio wheel](images/1.jpg)

| | |
|---|---|
| ![Searching for songs on the phone](images/2.jpg) | ![The My Music row on the radio wheel](images/3.jpg) |

Your own songs in the car, found and added without leaving the title. A native Linux mod for
[PengVIn](https://git.gtahub.st/pengvin-community), for title build 1.0.2.1.

- **On the phone**, the My Music app searches for songs (songs only, not every video), adds them to
  your list, moves them and removes them.
- **In the car**, the radio wheel gets a fourth row, My Music, below On Demand, with a tile and cover for every
  song. A song plays with the title's own radio switched off. No station is added to the radio.

The car's volume (LOW, MEDIUM, LOUD), the radio volume in the title's settings, speech, distance and
leaving a car with its engine running all work as with the title's stations.

## First use

1. Switch the mod on in PengVIn's Mods page and start the title.
2. Take out the phone, open **My Music**, press Enter on *Add a song*, type, and press Enter again.
3. Choose a song. The first one also downloads yt-dlp and Deno, about 84 MB (140 MB on disk), once. The
   phone and the wheel show how far it is.
4. Get in a car, open the radio wheel and scroll down past On Demand, or press M.

## Controls

| Where | Keyboard and mouse | Controller |
|---|---|---|
| Wheel: to and from the row | scroll, or M | right stick up / down |
| Wheel: previous / next song | Q / E or left / right | LB / RB, or right stick |
| Wheel: on / off | R | A |
| Phone: list | arrows, Enter to move a song, Tab to remove it | D-pad, A, Y |
| Phone: search | type, Enter | needs a keyboard |

These keys are taken only while the row or the app is up. Settings (volume, shuffle, whether a car left running
keeps playing) are under Settings > PengVIn > Mods.

## What it needs and what it sends

- `curl` installed, and the internet. Searches go to YouTube Music, and songs and covers come from YouTube.
  YouTube may refuse connections through a VPN.
- yt-dlp and Deno come from their official GitHub releases, in versions fixed by this mod and checked by
  SHA-256. If a song won't load because yt-dlp is out of date, yt-dlp updates itself from its own releases, at
  most once a day.
- Everything is in the mod's data folder, `<mods>/.pengvin/data/my-music/`: `songs.txt` (the list, which you
  can also edit), up to 1 GiB of songs in `cache/`, covers and the two programs in `bin/`.

You are responsible for what you load: follow YouTube's terms and the law where you live. The mod holds no
songs and gets round no payment or copy protection.

## Known limits

- Only in vehicles with a radio, not on foot with headphones.
- Tested with a keyboard and mouse at 2560x1440 in English. A controller, other screens and other languages
  should work but are untested; the wheel's row names are always English.
- The faint dark circle behind the mouse on the wheel is hidden in the title's rows too, to match this one.

## Building

```
cargo build --release --locked
cargo test --release --locked
```

Then put `target/release/libmy_music.so`, `mod.toml` and `icon.png` in `<mods>/my-music/`. No system
libraries are needed beyond the C library. Tests that use the network or write pictures are skipped unless
asked for with `-- --include-ignored`.

## Licence and credits

GPL-3.0-or-later (`LICENSE`). It began as a change to **Nubston Radio Manager** by Cornelius Nubston, which is
based on **Spotify Radio** by Alex Guale Muñoz and its native Linux port. `NOTICE` says what came from where.
Not affiliated with YouTube, Google, the yt-dlp or Deno projects, or PengVIn.
