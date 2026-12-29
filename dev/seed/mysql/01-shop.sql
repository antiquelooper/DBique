-- Sample "shop" schema for manual testing. Loaded once into an empty volume.
-- The image's init client defaults to latin1, which would double-encode the Korean literals below.
SET NAMES utf8mb4;
CREATE DATABASE IF NOT EXISTS shop CHARACTER SET utf8mb4 COLLATE utf8mb4_0900_ai_ci;
USE shop;

-- MySQL runs the first of these comments, MariaDB the second.
/*!80000 SET SESSION cte_max_recursion_depth = 10000 */ /*M! SET SESSION max_recursive_iterations = 10000 */;

CREATE TABLE users (
  id INT UNSIGNED AUTO_INCREMENT PRIMARY KEY,
  email VARCHAR(255) NOT NULL UNIQUE,
  name VARCHAR(100) NOT NULL,
  country CHAR(2) NOT NULL,
  is_active TINYINT(1) NOT NULL DEFAULT 1,
  balance DECIMAL(12, 2) NOT NULL DEFAULT 0,
  created_at DATETIME(3) NOT NULL,
  last_login_at TIMESTAMP NULL
) COMMENT = 'Shop customers';

CREATE TABLE products (
  id INT UNSIGNED AUTO_INCREMENT PRIMARY KEY,
  sku VARCHAR(32) NOT NULL UNIQUE,
  name VARCHAR(200) NOT NULL,
  category ENUM('weapon', 'armor', 'potion', 'cosmetic', 'currency') NOT NULL,
  price DECIMAL(10, 2) NOT NULL,
  stock INT NOT NULL,
  attributes JSON NULL
);

CREATE TABLE orders (
  id BIGINT UNSIGNED AUTO_INCREMENT PRIMARY KEY,
  user_id INT UNSIGNED NOT NULL,
  status ENUM('pending', 'paid', 'shipped', 'cancelled', 'refunded') NOT NULL,
  total DECIMAL(12, 2) NOT NULL DEFAULT 0,
  ordered_at DATETIME NOT NULL,
  note TEXT NULL,
  FOREIGN KEY (user_id) REFERENCES users (id),
  INDEX idx_orders_status (status, ordered_at)
);

CREATE TABLE order_items (
  order_id BIGINT UNSIGNED NOT NULL,
  product_id INT UNSIGNED NOT NULL,
  quantity SMALLINT UNSIGNED NOT NULL,
  unit_price DECIMAL(10, 2) NOT NULL,
  PRIMARY KEY (order_id, product_id),
  FOREIGN KEY (order_id) REFERENCES orders (id),
  FOREIGN KEY (product_id) REFERENCES products (id)
);

-- 5000 rows: more than the 1000-row cap, to see the "truncated" notice.
CREATE TABLE events (
  id BIGINT UNSIGNED AUTO_INCREMENT PRIMARY KEY,
  user_id INT UNSIGNED NOT NULL,
  type VARCHAR(20) NOT NULL,
  payload JSON NOT NULL,
  created_at DATETIME(3) NOT NULL,
  INDEX idx_events_user (user_id, created_at)
);

-- One column per awkward type, to check value mapping in the grid.
CREATE TABLE type_samples (
  id INT AUTO_INCREMENT PRIMARY KEY,
  label VARCHAR(50) NOT NULL,
  big_signed BIGINT NULL,
  big_unsigned BIGINT UNSIGNED NULL,
  dec_val DECIMAL(30, 10) NULL,
  float_val FLOAT NULL,
  double_val DOUBLE NULL,
  date_val DATE NULL,
  time_val TIME(3) NULL,
  datetime_val DATETIME(6) NULL,
  ts_val TIMESTAMP NULL,
  year_val YEAR NULL,
  bit_val BIT(8) NULL,
  bin_val VARBINARY(16) NULL,
  blob_val BLOB NULL,
  json_val JSON NULL,
  enum_val ENUM('a', 'b') NULL,
  set_val SET('x', 'y', 'z') NULL,
  text_val TEXT NULL
);

INSERT INTO users (email, name, country, is_active, balance, created_at, last_login_at)
WITH RECURSIVE seq (n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM seq WHERE n < 50)
SELECT
  CONCAT('user', n, '@example.com'),
  ELT(1 + n % 10, '김민준', '이서연', '박지호', '최수아', '정도윤', 'Alice', 'Bob', 'Carol', 'Dave', 'Eve'),
  ELT(1 + n % 5, 'KR', 'US', 'JP', 'DE', 'BR'),
  n % 7 <> 0,
  ROUND((n * 37.11) % 1000, 2),
  TIMESTAMP('2026-01-01') + INTERVAL n * 1931 MINUTE,
  IF(n % 4 = 0, NULL, TIMESTAMP('2026-11-01') + INTERVAL n * 613 MINUTE)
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

INSERT INTO orders (user_id, status, ordered_at, note)
WITH RECURSIVE seq (n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM seq WHERE n < 300)
SELECT
  1 + (n * 7) % 50,
  ELT(1 + n % 5, 'pending', 'paid', 'shipped', 'cancelled', 'refunded'),
  TIMESTAMP('2026-06-01') + INTERVAL n * 173 MINUTE,
  IF(n % 10 = 0, '선물 포장 요청', NULL)
FROM seq;

-- p * 3 mod 7 hits every residue, so each order gets about three products.
INSERT INTO order_items (order_id, product_id, quantity, unit_price)
SELECT o.id, p.id, 1 + (o.id + p.id) % 3, p.price
FROM orders o
JOIN products p ON (o.id + p.id * 3) % 7 = 0;

UPDATE orders o
JOIN (SELECT order_id, SUM(quantity * unit_price) AS s FROM order_items GROUP BY order_id) t
  ON t.order_id = o.id
SET o.total = t.s;

INSERT INTO events (user_id, type, payload, created_at)
WITH RECURSIVE seq (n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM seq WHERE n < 5000)
SELECT
  1 + n % 50,
  ELT(1 + n % 4, 'login', 'purchase', 'logout', 'level_up'),
  JSON_OBJECT('ip', CONCAT('10.0.', n % 256, '.', n % 200), 'client', ELT(1 + n % 3, 'android', 'ios', 'pc')),
  TIMESTAMP('2026-10-01') + INTERVAL n * 7 MINUTE
FROM seq;

INSERT INTO type_samples
  (label, big_signed, big_unsigned, dec_val, float_val, double_val, date_val, time_val, datetime_val,
   ts_val, year_val, bit_val, bin_val, blob_val, json_val, enum_val, set_val, text_val)
VALUES
  ('typical', 42, 42, 1234.5678901234, 3.14, 2.718281828459045, '2026-12-03', '13:45:01.250',
   '2026-12-03 13:45:01.123456', '2026-12-03 04:45:01', 2026, b'10100101', UNHEX('DEADBEEF'),
   UNHEX('89504E470D0A1A0A'), '{"nested": {"a": [1, 2, 3]}, "ok": true}', 'a', 'x,z', '한글 텍스트 ✓'),
  ('beyond 2^53', 9007199254740993, 18446744073709551615, 12345678901234567890.0123456789, -0.5, 1e308,
   '1970-01-01', '-838:59:59.000', '9999-12-31 23:59:59.999999', '2038-01-19 03:14:07', 1901, b'11111111',
   UNHEX('00'), UNHEX(''), '[]', 'b', '', REPEAT('long text ', 200)),
  ('all null', NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL);

CREATE VIEW v_order_summary AS
SELECT u.id AS user_id, u.name, u.country, COUNT(o.id) AS orders, COALESCE(SUM(o.total), 0) AS spent
FROM users u
LEFT JOIN orders o ON o.user_id = u.id AND o.status IN ('paid', 'shipped')
GROUP BY u.id, u.name, u.country;
