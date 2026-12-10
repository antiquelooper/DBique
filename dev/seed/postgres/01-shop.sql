-- Sample "shop" database for manual testing, the PostgreSQL twin of the MySQL sample, plus the
-- empty database `dbique` the integration tests work in. Loaded once into an empty volume (psql
-- runs it, so \connect works).

CREATE DATABASE shop;
CREATE DATABASE dbique;

\connect shop

CREATE TYPE product_category AS ENUM ('weapon', 'armor', 'potion', 'cosmetic', 'currency');
CREATE TYPE order_status AS ENUM ('pending', 'paid', 'shipped', 'cancelled', 'refunded');
CREATE TYPE mood AS ENUM ('happy', 'sad', 'curious');

CREATE TABLE users (
  id integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  email varchar(255) NOT NULL UNIQUE,
  name varchar(100) NOT NULL,
  country char(2) NOT NULL,
  is_active boolean NOT NULL DEFAULT true,
  balance numeric(12, 2) NOT NULL DEFAULT 0,
  created_at timestamp(3) NOT NULL,
  last_login_at timestamptz
);
COMMENT ON TABLE users IS 'Shop customers';

CREATE TABLE products (
  id integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  sku varchar(32) NOT NULL UNIQUE,
  name varchar(200) NOT NULL,
  category product_category NOT NULL,
  price numeric(10, 2) NOT NULL,
  stock integer NOT NULL,
  attributes jsonb
);

CREATE TABLE orders (
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  user_id integer NOT NULL REFERENCES users (id),
  status order_status NOT NULL,
  total numeric(12, 2) NOT NULL DEFAULT 0,
  ordered_at timestamp NOT NULL,
  note text
);
CREATE INDEX idx_orders_status ON orders (status, ordered_at);

CREATE TABLE order_items (
  order_id bigint NOT NULL REFERENCES orders (id),
  product_id integer NOT NULL REFERENCES products (id),
  quantity smallint NOT NULL,
  unit_price numeric(10, 2) NOT NULL,
  PRIMARY KEY (order_id, product_id)
);

-- 5000 rows: more than the 1000-row cap, to see the "truncated" notice and the pages.
CREATE TABLE events (
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  user_id integer NOT NULL,
  type varchar(20) NOT NULL,
  payload jsonb NOT NULL,
  created_at timestamp(3) NOT NULL
);
CREATE INDEX idx_events_user ON events (user_id, created_at);

-- One column per awkward type, to check value mapping in the grid.
CREATE TABLE type_samples (
  id integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  label text NOT NULL,
  small_val smallint,
  int_val integer,
  big_val bigint,
  num_val numeric,
  real_val real,
  double_val double precision,
  bool_val boolean,
  bytea_val bytea,
  json_val json,
  jsonb_val jsonb,
  uuid_val uuid,
  date_val date,
  ts_val timestamp(6),
  tstz_val timestamptz,
  interval_val interval,
  int_array integer[],
  text_array text[],
  enum_val mood,
  inet_val inet,
  text_val text
);

INSERT INTO users (email, name, country, is_active, balance, created_at, last_login_at)
SELECT
  'user' || n || '@example.com',
  (ARRAY['김민준', '이서연', '박지호', '최수아', '정도윤', 'Alice', 'Bob', 'Carol', 'Dave', 'Eve'])[1 + n % 10],
  (ARRAY['KR', 'US', 'JP', 'DE', 'BR'])[1 + n % 5],
  n % 7 <> 0,
  round((n * 37.11) % 1000, 2),
  timestamp '2026-01-01' + n * interval '1931 minutes',
  CASE WHEN n % 4 <> 0 THEN timestamptz '2026-11-01 00:00:00+00' + n * interval '613 minutes' END
FROM generate_series(1, 50) AS n;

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
SELECT
  1 + (n * 7) % 50,
  (ARRAY['pending', 'paid', 'shipped', 'cancelled', 'refunded'])[1 + n % 5]::order_status,
  timestamp '2026-06-01' + n * interval '173 minutes',
  CASE WHEN n % 10 = 0 THEN '선물 포장 요청' END
FROM generate_series(1, 300) AS n;

-- p * 3 mod 7 hits every residue, so each order gets about three products.
INSERT INTO order_items (order_id, product_id, quantity, unit_price)
SELECT o.id, p.id, 1 + (o.id + p.id) % 3, p.price
FROM orders o
JOIN products p ON (o.id + p.id * 3) % 7 = 0;

UPDATE orders o
SET total = t.s
FROM (SELECT order_id, sum(quantity * unit_price) AS s FROM order_items GROUP BY order_id) t
WHERE t.order_id = o.id;

INSERT INTO events (user_id, type, payload, created_at)
SELECT
  1 + n % 50,
  (ARRAY['login', 'purchase', 'logout', 'level_up'])[1 + n % 4],
  jsonb_build_object('ip', '10.0.' || n % 256 || '.' || n % 200, 'client', (ARRAY['android', 'ios', 'pc'])[1 + n % 3]),
  timestamp '2026-10-01' + n * interval '7 minutes'
FROM generate_series(1, 5000) AS n;

INSERT INTO type_samples
  (label, small_val, int_val, big_val, num_val, real_val, double_val, bool_val, bytea_val, json_val,
   jsonb_val, uuid_val, date_val, ts_val, tstz_val, interval_val, int_array, text_array, enum_val,
   inet_val, text_val)
VALUES
  ('typical', 7, 42, 42, 1234.5678901234, 3.14, 2.718281828459045, true, '\xdeadbeef',
   '{"nested": {"a": [1, 2, 3]}, "ok": true}', '{"b": 2, "a": 1}', 'a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11',
   '2026-12-03', '2026-12-03 13:45:01.123456', '2026-12-03 13:45:01+09', '1 day 02:03:04',
   '{1,2,3}', '{"a b",c,NULL}', 'happy', '192.168.0.1/24', '한글 텍스트 ✓'),
  ('beyond 2^53', -32768, -2147483648, 9007199254740993, 12345678901234567890.0123456789, 'NaN',
   'Infinity', false, '\x', '[]', '[]', '00000000-0000-0000-0000-000000000000', '1970-01-01',
   '9999-12-31 23:59:59.999999', 'infinity', '-1 year -2 mons', '{}', '{}', 'curious', '::1',
   repeat('long text ', 200)),
  ('extremes', 32767, 2147483647, -9223372036854775808, -0.000000000000000001, '-Infinity', -0.5,
   true, '\x89504e470d0a1a0a', 'null', '{"deep": {"list": [true, null, 1.5]}}', NULL, '4713-01-01 BC',
   '2000-02-29 00:00:00', '1999-12-31 23:59:59.5+00', '00:00:00.000001', '{{1,2},{3,4}}', '{"x\"y"}',
   'sad', '2001:db8::/32', ''),
  ('all null', NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL,
   NULL, NULL, NULL, NULL, NULL, NULL);

CREATE VIEW v_order_summary AS
SELECT u.id AS user_id, u.name, u.country, count(o.id) AS orders, coalesce(sum(o.total), 0) AS spent
FROM users u
LEFT JOIN orders o ON o.user_id = u.id AND o.status IN ('paid', 'shipped')
GROUP BY u.id, u.name, u.country;

-- A materialized view: listed apart from tables and views.
CREATE MATERIALIZED VIEW mv_product_sales AS
SELECT p.id AS product_id, p.name, sum(i.quantity) AS sold, sum(i.quantity * i.unit_price) AS revenue
FROM products p
JOIN order_items i ON i.product_id = p.id
GROUP BY p.id, p.name;

-- A partitioned table: the tree shows the parent only, never its partitions.
CREATE TABLE page_views (
  id bigint GENERATED ALWAYS AS IDENTITY,
  user_id integer,
  path varchar(200) NOT NULL,
  viewed_at timestamp NOT NULL,
  PRIMARY KEY (id, viewed_at)
) PARTITION BY RANGE (viewed_at);
CREATE TABLE page_views_2026_09 PARTITION OF page_views
  FOR VALUES FROM ('2026-09-01') TO ('2026-10-01');
CREATE TABLE page_views_2026_10 PARTITION OF page_views
  FOR VALUES FROM ('2026-10-01') TO ('2026-11-01');

INSERT INTO page_views (user_id, path, viewed_at)
SELECT
  CASE WHEN n % 7 <> 0 THEN 1 + n % 50 END,
  (ARRAY['/', '/products/', '/cart', '/orders/', '/search?q='])[1 + n % 5] || n % 997,
  timestamp '2026-09-01' + n * interval '30 minutes'
FROM generate_series(1, 2000) AS n;

-- A second schema: its tables complete as `analytics.daily_sales`.
CREATE SCHEMA analytics;
CREATE TABLE analytics.daily_sales (
  day date PRIMARY KEY,
  orders integer NOT NULL,
  revenue numeric(12, 2) NOT NULL
);
INSERT INTO analytics.daily_sales (day, orders, revenue)
SELECT ordered_at::date, count(*), sum(total)
FROM orders
GROUP BY ordered_at::date;
