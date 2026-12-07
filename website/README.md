# The HybridSlicer website

The source of [hybridslicer.de](https://hybridslicer.de): plain static pages in English and German,
made by a small Python script. No PHP, no database, no Node server.

    python3 website/build.py          # writes website/dist/ (not committed)

It needs Python 3. With [Pillow](https://pypi.org/project/pillow/) the pictures become small WebP
files and the icons and the share picture are made in their sizes; without it the PNG files are
copied as they are.

## Where the content comes from

The wording of the pages is in `pages.py`, but what they show of the program comes from the
repository, so the site follows each release. Rebuild after any of these change:

| On the site | From |
| --- | --- |
| Wiki (`/wiki/`) | `docs/manual.md` and its pictures in `docs/manual/images/` |
| Changelog (`/changelog/`) | every `release-notes/vX.Y.Z.md`, newest first, dated by its git tag |
| Download links and the version | the version in `Cargo.toml`, and the file names `release.yml` gives the installers |
| Every feature, the apt, Flatpak and checksum commands | the `## Features` and `## Download` sections of `README.md` |
| Screenshots on the start page | `docs/*.png` and `docs/manual/images/` (made by `docs/make-pictures.sh`) |
| Icons and the share picture | `assets/icon-256.png`, `assets/icon-512.png` |

`build.py` reads the README by its structure: each `<details>` block under `## Features` becomes
an entry of the feature list, and the commands under `## Download` are found by what they run
(`apt install`, `flatpak install`, `gpg --verify`). The build stops with a message if one goes
missing. In the browser, `site.js` asks GitHub for the newest release and points the download
buttons at its files, so they stay right even before the site is rebuilt.

Build the site after the release is published: before that, the new version's files don't
exist yet.

| File | What |
| --- | --- |
| `build.py` | Reads the repository, renders Markdown, makes the pictures, writes every page |
| `pages.py` | The pages and their wording, each in English and German |
| `src/site.css`, `src/site.js` | Look and behaviour (theme, language, the plate on the start page, the wiki's search) |
| `src/fonts/` | IBM Plex Sans, IBM Plex Mono and Archivo, under the SIL Open Font License (`OFL.txt`) |
| `src/htaccess` | Server settings, copied to `dist/.htaccess` |

## Putting it online (Hostinger)

1. Build: `python3 website/build.py`. Everything lands in `website/dist/`.
2. In hPanel open **Files → File Manager → public_html** (delete the default `default.php`).
3. Upload the **contents** of `dist/` (not the folder itself), including the hidden `.htaccess`
   file. Zip `dist/`, upload the zip, then use *Extract* in the File Manager.
4. In hPanel turn on the free **SSL** certificate for hybridslicer.de. The `.htaccess` then sends
   every visitor to `https://hybridslicer.de`.

Before going live, fill in the placeholders on the Impressum page (`pages.py`, function
`impressum`): a German site needs a real address and email.
