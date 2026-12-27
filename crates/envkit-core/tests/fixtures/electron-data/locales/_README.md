EnvKit language files
=====================

Drop a <code>.json file in this folder to add or override a UI language — e.g.
"fr.json" for French. EnvKit loads every *.json here at startup (files starting
with "_" are ignored) and shows them in the language picker.

Format (see _template.json for the full, current key list):

  {
    "_meta": { "label": "Français", "dir": "ltr" },   // "dir": "rtl" for right-to-left
    "translation": { ...same keys as _template.json, values translated... }
  }

- The filename (minus .json) is the language code.
- "_meta.label" is the name shown in the picker (in that language's own script).
- Keep the keys; translate only the values. Missing keys fall back to English.
- Keep placeholders like {{name}} and tags like <mono>…</mono> intact.

Copy _template.json to <code>.json, set _meta, translate, and restart EnvKit.
