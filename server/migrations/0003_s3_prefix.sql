-- Add required S3 object key prefix (defaults to 'cloudcove/').
ALTER TABLE storage_profiles ADD COLUMN prefix TEXT NOT NULL DEFAULT 'cloudcove/';
