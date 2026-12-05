-- SQL sample.

-- Create the users table.
CREATE TABLE users (
  id INTEGER PRIMARY KEY
);

-- Add an index.
CREATE INDEX idx_users ON users (id);
