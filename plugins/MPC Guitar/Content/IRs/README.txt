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
