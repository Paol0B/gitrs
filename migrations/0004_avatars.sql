-- Custom avatars: the stored file name (<content hash>.<ext>) under data_dir/avatars/<kind>/<id>/.
ALTER TABLE users ADD COLUMN avatar TEXT;
ALTER TABLE projects ADD COLUMN avatar TEXT;
