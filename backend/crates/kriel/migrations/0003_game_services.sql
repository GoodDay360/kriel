ALTER TABLE apps ADD COLUMN kind TEXT NOT NULL DEFAULT 'app';

CREATE TABLE IF NOT EXISTS game_servers (
    app_id TEXT PRIMARY KEY,
    game TEXT NOT NULL,
    mc_version TEXT NOT NULL,
    loader TEXT NOT NULL DEFAULT 'fabric',
    loader_version TEXT,
    java_major INTEGER,
    java_path TEXT,
    server_dir TEXT NOT NULL,
    install_state TEXT NOT NULL DEFAULT 'pending',
    install_error TEXT,
    install_log TEXT NOT NULL DEFAULT '',
    memory_mb INTEGER NOT NULL DEFAULT 2048,
    motd TEXT NOT NULL DEFAULT 'A Minecraft Server',
    accept_eula INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    FOREIGN KEY (app_id) REFERENCES apps(id) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS game_mods (
    app_id TEXT NOT NULL,
    project_id TEXT NOT NULL,
    slug TEXT NOT NULL,
    title TEXT NOT NULL,
    version_id TEXT NOT NULL,
    version_number TEXT NOT NULL,
    filename TEXT NOT NULL,
    icon_url TEXT,
    auto_update INTEGER NOT NULL DEFAULT 1,
    installed_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (app_id, project_id),
    FOREIGN KEY (app_id) REFERENCES apps(id) ON DELETE CASCADE
);
