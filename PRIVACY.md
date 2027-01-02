# Privacy

Two programs: the **Devil's Rage app**, a window around our corp's own sites (the mapper, devilsrage.duckdns.org, and SeAT, seatdevilsrage.duckdns.org), and **Devil's Peepshow**, the previews, bars, hotkeys and recordings, which works on its own and sends nothing to those sites.

Neither holds an EVE password or login. Neither reads EVE's memory. Nothing is sent to anyone but the places named here.

## What they read on your PC
- **EVE's chat logs** (Documents\EVE\logs\Chatlogs): which system each of your characters is in, and whether a client keeps a log at all.
- **The clipboard**: a probe scan, a D-scan or a structure link you copied in EVE. Anything else is ignored.
- **The titles of EVE's windows**: which character each client is.
- **Pictures of your EVE clients' windows**: for the previews, recordings, cameras and the planet scanner. Nothing else on your screen.
- **The sound of a client**, only while you record or watch with it.
- **EVE's settings files** and the launcher's own logs and window: profiles, which characters are on which account, Omega and PLEX as the launcher shows them. Never the launcher's stored logins.

## What they do in EVE
They bring a client to the front, move and close windows, and press buttons in the EVE **launcher** when you ask for a group to start. They never press a key or click in an EVE client by themselves, and one press of yours never reaches more than one client.

One thing passes your own presses on: **Other PCs → Fly it** in Peepshow. It is off until you switch it on, on the PC where the client runs. While it's on, what you press in that one window goes to that one client on your other PC, one for one.

## What is sent, and where
| What | Where to | When | Turn it off |
|---|---|---|---|
| Your characters' system, and which of your clients are open | Our mapper | When it changes, and every two minutes | Settings → Location |
| Probe scans, D-scans and structure links you copy in EVE | Our mapper | When you copy one | Settings → Probe scans |
| A client's picture and sound | The corp members you share it with, through our relay | While you share a camera | Stop sharing |
| What a hole watch noticed (a flare, a ship coming through) | Our mapper | While you watch a hole | Stop watching |
| Your accounts: names you gave them, characters, launch groups, Omega and PLEX | SeAT | When they change, once you're signed in there | Don't sign in to SeAT, or use Peepshow alone |
| Planet scans, save files, setups you share | SeAT | When you press the button | Don't press it |
| Character numbers, to get their names and portraits | EVE's own public servers | When a name isn't known yet | |
| A request for app settings; nothing about you in it | Our mapper | At start and every 30 minutes | |
| An update check | GitHub | After start, then every 4 hours | Installing always asks first |
| The mapper's package (only downloaded) | GitHub | When you switch on "Mapper on this PC" | Settings → Mapper on this PC |

**Characters you mark as spies or hidden stay on your PC**: none of the above is ever sent about them, and other PCs are only told how many there are.

**Your other PCs** (Peepshow → Other PCs, off until switched on): PCs you paired talk straight to each other over your own network, encrypted. Nothing of it goes over the internet or to us.

**Parsec** (optional): the PI page can start it with the computer ID you saved. The ID stays on your PC.

Pages you open in the app (mapper, SeAT, EVE's login page, Discord) work as they do in a browser, under those sites' own rules.

## Kept on your PC
Settings and logs: `%APPDATA%` and `%LOCALAPPDATA%`, folders `com.tsawind.devilsrage` and `com.tsawind.peepshow`. Recordings: the folder you chose. Copies of EVE's settings files, made before anything changes them: next to EVE's own profiles, in "Devils Rage snapshots" and "Devils Rage backups". Uninstalling removes the programs; delete those folders to remove the rest.

## A setup somebody shares
A shared setup (.devilsetup) holds window spots, overview, shortcuts and the like. Left out: chat channels, folders, anything with an item or a person in it. One you open is checked first, and only plain settings are taken from it.

## Questions
Open an issue at https://github.com/tsawind/devils-rage-app/issues or ask Tsawind in game.
