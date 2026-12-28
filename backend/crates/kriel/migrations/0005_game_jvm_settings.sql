ALTER TABLE game_servers ADD COLUMN xms_mb INTEGER;
ALTER TABLE game_servers ADD COLUMN custom_args TEXT NOT NULL DEFAULT '';
