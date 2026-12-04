MPC Guitar - your impulse responses
===================================

Copy guitar cabinet impulse-response WAV files into this folder (IRs, inside
the installed "MPC Guitar Project - VST - MPC Guitar" folder). Then remove and
re-add MPC Guitar on the insert, or reload your project, and they appear on the
Cab control after the factory IRs.

- Formats: PCM 8/16/24/32-bit or 32-bit float WAV, any sample rate, mono or
  stereo (stereo is mixed to mono). Files that cannot be read are skipped.
- Only the first 1 second of each file is used. Longer IRs cost more CPU.
- Up to 64 files are loaded, in file-name order. A leading number only sets the
  order and is hidden: "01 - My Cab.wav" shows as "My Cab".
- Keep names short; about 12 characters fit on the MPC screen.
- Projects remember the IR by file name. Renaming or removing a file makes
  projects that used it fall back to the Cab position they were saved with.
- Installing a new version of the plugin by replacing this whole folder deletes
  your IRs. Copy them out first, or copy only the new VST folder over.

Where to get IRs
----------------
The plugin ships with only six cabinets so it works out of the box; it is
meant to be used with IRs you choose. IRs here are for your own use, so any
licence that lets you use them is fine. Some free sources:

- Darwin's Cat: 69 free cabinet IRs by style and cabinet size (CC BY 4.0).
  https://darwinscat.com/felitronics/ir/guitar-cab-free-irs
  Their Orbit Guitar Cab Builder app also makes your own:
  https://darwinscat.com/felitronics/orbit-guitar-cab-builder
- Jester Dyne Productions: the full Brutal Pack (15 measured 4x12 IRs, CC0)
  and the Emerald Pack (Marshall 1960AX, Greenbacks).
  https://jester-dyne-productions.com
  Both are also downloadable from
  https://darwinscat.com/sound-utils/cabinet-ir-utility
- Freesound: search for "cabinet impulse response"; check each file's licence.
  https://freesound.org
- Most amp and speaker makers and IR vendors offer free sample packs. Use the
  44.1 kHz versions if offered (the MPC's rate), or any rate: the plugin
  resamples.

Tip: many packs include several microphone positions of one cabinet. Try a few
and keep the ones you like; every loaded IR uses memory.
