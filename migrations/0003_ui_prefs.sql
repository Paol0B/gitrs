-- Further per-user UI preferences (custom theme colors, layout, density, tab width, font size),
-- validated by models::ui_prefs. Kept as one JSON object: only the web UI reads it.
ALTER TABLE users ADD COLUMN ui_prefs TEXT NOT NULL DEFAULT '{}';
