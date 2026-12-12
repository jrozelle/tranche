-- Notifications Web Push : un abonnement par navigateur (endpoint), et les tomes déjà annoncés à chacun.
CREATE TABLE push_sub (
    id          TEXT PRIMARY KEY,
    user        TEXT NOT NULL,
    endpoint    TEXT NOT NULL UNIQUE,
    p256dh      TEXT NOT NULL,
    auth        TEXT NOT NULL,
    origin      TEXT NOT NULL,
    created_at  INTEGER NOT NULL,
    updated_at  INTEGER NOT NULL,
    deleted_at  INTEGER
);
CREATE TABLE push_sent (
    user        TEXT NOT NULL,
    entry_id    TEXT NOT NULL,
    sent_at     INTEGER NOT NULL,
    PRIMARY KEY (user, entry_id)
);
