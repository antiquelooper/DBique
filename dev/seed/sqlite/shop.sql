-- Sample "shop" database for manual testing, the SQLite twin of the MySQL sample: load it into a
-- new, empty file (see README.md). Dates are ISO 8601 text, SQLite's usual choice.

CREATE TABLE users (
  id INTEGER PRIMARY KEY,
  email TEXT NOT NULL UNIQUE,
  name TEXT NOT NULL,
  country TEXT NOT NULL CHECK (length(country) = 2),
  is_active INTEGER NOT NULL DEFAULT 1,
  balance NUMERIC NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL,
  last_login_at TEXT
);

CREATE TABLE products (
  id INTEGER PRIMARY KEY,
  sku TEXT NOT NULL UNIQUE,
  name TEXT NOT NULL,
  category TEXT NOT NULL CHECK (category IN ('weapon', 'armor', 'potion', 'cosmetic', 'currency')),
  price REAL NOT NULL,
  stock INTEGER NOT NULL,
  attributes TEXT -- JSON
);

CREATE TABLE orders (
  id INTEGER PRIMARY KEY,
  user_id INTEGER NOT NULL REFERENCES users (id),
  status TEXT NOT NULL CHECK (status IN ('pending', 'paid', 'shipped', 'cancelled', 'refunded')),
  total REAL NOT NULL DEFAULT 0,
  ordered_at TEXT NOT NULL,
  note TEXT
);
CREATE INDEX idx_orders_status ON orders (status, ordered_at);

CREATE TABLE order_items (
  order_id INTEGER NOT NULL REFERENCES orders (id),
  product_id INTEGER NOT NULL REFERENCES products (id),
  quantity INTEGER NOT NULL,
  unit_price REAL NOT NULL,
  PRIMARY KEY (order_id, product_id)
);

-- 5000 rows: more than the 1000-row cap, to see the "truncated" notice and the pages.
CREATE TABLE events (
  id INTEGER PRIMARY KEY,
  user_id INTEGER NOT NULL,
  type TEXT NOT NULL,
  payload TEXT NOT NULL, -- JSON
  created_at TEXT NOT NULL
);
CREATE INDEX idx_events_user ON events (user_id, created_at);

-- One column per storage class, to check value mapping in the grid. `mixed` declares no type and
-- holds a different storage class in each row; `date_val` holds a date in each of SQLite's forms.
CREATE TABLE type_samples (
  id INTEGER PRIMARY KEY,
  label TEXT NOT NULL,
  int_val INTEGER,
  big_val INTEGER,
  real_val REAL,
  text_val TEXT,
  blob_val BLOB,
  null_val TEXT,
  date_val,
  mixed
);

WITH RECURSIVE seq (n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM seq WHERE n < 50)
INSERT INTO users (email, name, country, is_active, balance, created_at, last_login_at)
SELECT
  'user' || n || '@example.com',
  json_extract('["김민준", "이서연", "박지호", "최수아", "정도윤", "Alice", "Bob", "Carol", "Dave", "Eve"]', '$[' || (n % 10) || ']'),
  json_extract('["KR", "US", "JP", "DE", "BR"]', '$[' || (n % 5) || ']'),
  n % 7 <> 0,
  round(n * 19.37, 2),
  datetime('2026-01-01', '+' || (n * 1931) || ' minutes'),
  CASE WHEN n % 4 <> 0 THEN datetime('2026-11-01', '+' || (n * 613) || ' minutes') END
FROM seq;

INSERT INTO products (sku, name, category, price, stock, attributes) VALUES
  ('W-001', 'Iron Sword', 'weapon', 12.50, 120, '{"damage": 14, "durability": 300}'),
  ('W-002', '강철 대검', 'weapon', 48.00, 35, '{"damage": 41, "durability": 520, "twoHanded": true}'),
  ('W-003', 'Elven Bow', 'weapon', 39.90, 18, '{"damage": 27, "range": 40}'),
  ('W-004', 'Fire Staff', 'weapon', 74.00, 7, '{"damage": 33, "element": "fire"}'),
  ('A-001', 'Leather Armor', 'armor', 15.00, 200, '{"defense": 8}'),
  ('A-002', '미스릴 갑옷', 'armor', 120.00, 4, '{"defense": 55, "weight": 6.5}'),
  ('A-003', 'Wooden Shield', 'armor', 9.99, 150, '{"defense": 5, "block": 0.12}'),
  ('A-004', 'Dragon Helm', 'armor', 88.80, 9, '{"defense": 21, "resist": ["fire", "poison"]}'),
  ('P-001', 'Health Potion', 'potion', 1.20, 5000, '{"heal": 50}'),
  ('P-002', 'Mana Potion', 'potion', 1.50, 4200, '{"mana": 40}'),
  ('P-003', '해독제', 'potion', 0.80, 900, '{"cures": ["poison"]}'),
  ('P-004', 'Elixir', 'potion', 25.00, 60, '{"heal": 999, "mana": 999}'),
  ('C-001', 'Red Cape', 'cosmetic', 4.99, 999, NULL),
  ('C-002', '벚꽃 날개', 'cosmetic', 19.99, 300, '{"season": "spring", "limited": true}'),
  ('C-003', 'Golden Frame', 'cosmetic', 9.99, 999, NULL),
  ('C-004', 'Pet Slime', 'cosmetic', 14.99, 250, '{"color": "blue"}'),
  ('G-001', 'Gem Pack 100', 'currency', 0.99, 99999, '{"gems": 100}'),
  ('G-002', 'Gem Pack 550', 'currency', 4.99, 99999, '{"gems": 550, "bonus": 50}'),
  ('G-003', 'Gem Pack 1200', 'currency', 9.99, 99999, '{"gems": 1200, "bonus": 200}'),
  ('G-004', 'Gem Pack 6500', 'currency', 49.99, 99999, '{"gems": 6500, "bonus": 1500}');

WITH RECURSIVE seq (n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM seq WHERE n < 300)
INSERT INTO orders (user_id, status, ordered_at, note)
SELECT
  1 + (n * 7) % 50,
  json_extract('["pending", "paid", "shipped", "cancelled", "refunded"]', '$[' || (n % 5) || ']'),
  datetime('2026-06-01', '+' || (n * 173) || ' minutes'),
  CASE WHEN n % 10 = 0 THEN '선물 포장 요청' END
FROM seq;

-- p * 3 mod 7 hits every residue, so each order gets about three products.
INSERT INTO order_items (order_id, product_id, quantity, unit_price)
SELECT o.id, p.id, 1 + (o.id + p.id) % 3, p.price
FROM orders o
JOIN products p ON (o.id + p.id * 3) % 7 = 0;

UPDATE orders
SET total = (SELECT round(sum(quantity * unit_price), 2) FROM order_items WHERE order_id = orders.id)
WHERE id IN (SELECT order_id FROM order_items);

WITH RECURSIVE seq (n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM seq WHERE n < 5000)
INSERT INTO events (user_id, type, payload, created_at)
SELECT
  1 + n % 50,
  json_extract('["login", "purchase", "logout", "level_up"]', '$[' || (n % 4) || ']'),
  json_object(
    'ip', '10.0.' || (n % 256) || '.' || (n % 200),
    'client', json_extract('["android", "ios", "pc"]', '$[' || (n % 3) || ']')
  ),
  strftime('%Y-%m-%d %H:%M:%f', '2026-10-01', '+' || (n * 7) || ' minutes')
FROM seq;

INSERT INTO type_samples
  (label, int_val, big_val, real_val, text_val, blob_val, null_val, date_val, mixed)
VALUES
  ('typical', 42, 42, 3.14, '한글 텍스트 ✓', x'DEADBEEF', NULL, '2026-12-03 13:45:01', 42),
  ('beyond 2^53', -9007199254740993, 9007199254740993, 1e308, '', x'', NULL, 1764769501,
   'text in a column without a type'),
  ('extremes', 0, -9223372036854775807 - 1, -0.5, replace(hex(zeroblob(200)), '00', 'long text '),
   x'89504E470D0A1A0A', NULL, 2461013.0729, 2.5),
  ('blob in mixed', 9223372036854775807, 9007199254740992, 0.1, 'x', x'00', NULL, NULL, x'00FF'),
  ('all null', NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL);

CREATE VIEW v_order_summary AS
SELECT u.id AS user_id, u.name, u.country, count(o.id) AS orders, coalesce(sum(o.total), 0) AS spent
FROM users u
LEFT JOIN orders o ON o.user_id = u.id AND o.status IN ('paid', 'shipped')
GROUP BY u.id, u.name, u.country;

-- Keeps an order's total and the product stock in step with items added later. Its body holds
-- statements of its own, each ending in `;`, inside one CREATE TRIGGER statement.
CREATE TRIGGER order_items_added AFTER INSERT ON order_items
BEGIN
  UPDATE orders SET total = round(total + NEW.quantity * NEW.unit_price, 2) WHERE id = NEW.order_id;
  UPDATE products SET stock = stock - NEW.quantity WHERE id = NEW.product_id;
END;
