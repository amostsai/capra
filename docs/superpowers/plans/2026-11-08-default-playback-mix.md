# Default playback mix correction

User choice: default playback must include Desktop Audio and Microphone together, while retaining independent tracks for editing (2026-11-08). This replaces the earlier pure-multitrack playback decision. Proceed within that approval; no additional approval gate.

Cause/evidence: both recent user MP4 files contain non-silent Microphone and Desktop Audio tracks. Ordinary players select one audio stream rather than mixing simultaneous stems. A microphone-only copy and a mixed playback copy were produced without changing the originals.

Implementation: keep capture MKV unchanged. For capra recordings with multiple uniquely named known audio sources, MP4 starts with default `Playback Mix`, followed by bitstream-copied original tracks in original relative order. Mix all enabled sources (including click effects), preserve source delays and gaps, avoid normalization attenuation, and limit peaks. Video remains copied. A single audio source needs no extra mix. Foreign multi-language MKVs remain unmixed.

Safety: reserve disk space for additional AAC; validate original packet counts, names and relative timelines as before, plus mix timing/data/default disposition. Publish and delete MKV only after all checks pass. Existing MP4 files are never overwritten.

Steps: (1) failing actual two-tone/delayed-microphone conversion regression; (2) minimal converter and validation change; (3) update track expectations, UI/help and version 0.2.1; (4) core/GUI tests, rebuild/package Ubuntu; (5) validate a copy of the user's recording through the new converter. Windows binaries are outside this Ubuntu fix delivery; shared source gets the fix for its next build.

Completed: actual RED/GREEN regression, 55 automated checks, external user-copy acceptance, one-hour four-audio-track conversion/full strict decode (583.66 s), release GUI close/retention tests, fmt/Clippy, Ubuntu 0.2.1 packaging and package-content/checksum verification passed. Validation details: `docs/validation-0.2.1.md`. Existing MP4 and Windows 0.2.0 delivery unchanged.
