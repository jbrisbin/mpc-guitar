# Factory impulse responses

Every `*.wav` file in this folder is embedded into the plugin at build time
(`tools/build.py` generates `build/generated/mpc_guitar_irs.h`) and offered on
the **Cab** parameter after the built-in **Direct** (no IR) choice.

These are the IRs every copy of the plugin ships with: a deliberately small
set of six distinct cabinets so the plugin works out of the box. Users are
expected to add their own without a rebuild by copying WAVs into `Content/IRs/`
in the installed plugin folder; those follow the factory IRs on Cab (see
`../Content/IRs/README.txt`, which lists free sources). Keep this set small:
every factory IR adds to every library and every user's memory use.

- **Formats:** PCM 8/16/24/32-bit or 32-bit float, any sample rate, mono or
  multichannel. Multichannel files are averaged to mono; the same IR is applied
  to both channels. The build fails with a message on anything else.
- **Sample rate:** IRs are resampled to the MPC's rate when the plugin is
  prepared, so 44.1, 48, and 96 kHz files can be mixed.
- **Length:** the first 1 s is used (`kMaxIrSeconds` in `src/MPCGuitar.cpp`).
  CPU cost grows with length; trim silent tails.
- **Level:** each IR is levelled to 0 dB average gain over 80 Hz–8 kHz
  (equal weight per octave), so cabinets play at about the dry level and at
  similar levels to each other. Use Gain to trim.
- **Order and names:** choices follow file-name order. A leading number is used
  only for sorting and is hidden: `01 - Greenback 4x12.wav` shows as
  `Greenback 4x12`. Keep names short (about 12 characters show on the MPC).
- **Saved projects find their IR by name** (and fall back to the saved
  position if it is gone). Renaming or removing a factory IR still changes
  older projects that used it, so avoid that once a release is out.
- **Licensing:** files here are redistributed in every build. Only add IRs you
  made yourself or whose licence allows redistribution in an MIT project.
