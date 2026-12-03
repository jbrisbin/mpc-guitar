# Impulse responses

Every `*.wav` file in this folder is embedded into the plugin at build time
(`tools/build.py` generates `build/generated/mpc_guitar_irs.h`) and offered on
the **Cab** parameter after the built-in **Direct** (no IR) choice.

- **Formats:** PCM 8/16/24/32-bit or 32-bit float, any sample rate, mono or
  multichannel. Multichannel files are averaged to mono; the same IR is applied
  to both channels. The build fails with a message on anything else.
- **Sample rate:** IRs are resampled to the MPC's rate when the plugin is
  prepared, so 44.1, 48, and 96 kHz files can be mixed.
- **Length:** the first 0.5 s is used (`kMaxIrSeconds` in `src/MPCGuitar.cpp`).
  CPU cost grows with length; trim silent tails.
- **Level:** each IR is normalised to unit energy, so switching cabinets keeps
  a similar loudness. Use Gain to trim.
- **Order and names:** choices follow file-name order. A leading number is used
  only for sorting and is hidden: `01 - Greenback 4x12.wav` shows as
  `Greenback 4x12`. Keep names short (about 12 characters show on the MPC).
- **Saved projects store the choice index.** Once you save projects, add new
  files at the end of the order and do not rename, remove, or reorder existing
  ones.
- **Licensing:** files here are redistributed in every build. Only add IRs you
  made yourself or whose licence allows redistribution in an MIT project.
