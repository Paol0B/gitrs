-- Per-user appearance preferences, with GitLab's ids (lib/gitlab/themes.rb, color_schemes.rb, color_modes.rb).
ALTER TABLE users ADD COLUMN theme_id INTEGER NOT NULL DEFAULT 3;        -- 3 Default, 1 Indigo, 4 Blue, 5 Green, 9 Red, 2 Gray
ALTER TABLE users ADD COLUMN color_scheme_id INTEGER NOT NULL DEFAULT 1; -- 1 Light .. 7 Dracula, 6 None
ALTER TABLE users ADD COLUMN color_mode_id INTEGER NOT NULL DEFAULT 3;   -- 1 Light, 2 Dark, 3 Auto
