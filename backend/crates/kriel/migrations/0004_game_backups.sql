ALTER TABLE game_servers ADD COLUMN backup_enabled INTEGER NOT NULL DEFAULT 0;
ALTER TABLE game_servers ADD COLUMN backup_interval_hours INTEGER NOT NULL DEFAULT 6;
ALTER TABLE game_servers ADD COLUMN backup_count INTEGER NOT NULL DEFAULT 1;
ALTER TABLE game_servers ADD COLUMN backup_root TEXT;
ALTER TABLE game_servers ADD COLUMN last_backup_at INTEGER;
ALTER TABLE game_servers ADD COLUMN last_backup_error TEXT;
