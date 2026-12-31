ALTER TABLE users ADD COLUMN role TEXT NOT NULL DEFAULT 'subuser';
ALTER TABLE users ADD COLUMN can_manage_users INTEGER NOT NULL DEFAULT 0;
UPDATE users SET role = 'admin', can_manage_users = 1 WHERE username = (SELECT username FROM users ORDER BY created_at ASC LIMIT 1);
