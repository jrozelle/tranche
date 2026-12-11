-- Journal des scans : qui a scanné, l'exemplaire touché (association) et ce que l'app en a fait.
ALTER TABLE scan_event ADD COLUMN user TEXT;
ALTER TABLE scan_event ADD COLUMN copy_id TEXT;
ALTER TABLE scan_event ADD COLUMN detail TEXT;
CREATE INDEX scan_event_at ON scan_event(scanned_at);
