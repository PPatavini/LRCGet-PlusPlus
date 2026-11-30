-- LRCGet++: generic key/value store for provider credentials, provider order and AI sync settings.
CREATE TABLE IF NOT EXISTS plusplus_settings (
  key TEXT PRIMARY KEY NOT NULL,
  value TEXT NOT NULL
);
