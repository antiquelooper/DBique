-- A large table (100,000 rows) for paging, Count and export on many rows.
SET NAMES utf8mb4;
USE shop;

-- MySQL runs the first of these comments, MariaDB the second.
/*!80000 SET SESSION cte_max_recursion_depth = 100000 */ /*M! SET SESSION max_recursive_iterations = 100000 */;

CREATE TABLE page_views (
  id BIGINT UNSIGNED AUTO_INCREMENT PRIMARY KEY,
  user_id INT UNSIGNED NULL,
  path VARCHAR(200) NOT NULL,
  status SMALLINT UNSIGNED NOT NULL,
  duration_ms INT UNSIGNED NOT NULL,
  referrer VARCHAR(200) NULL,
  created_at DATETIME(3) NOT NULL,
  INDEX idx_page_views_created (created_at),
  INDEX idx_page_views_user (user_id)
);

INSERT INTO page_views (user_id, path, status, duration_ms, referrer, created_at)
WITH RECURSIVE seq (n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM seq WHERE n < 100000)
SELECT
  -- Every 7th view is anonymous.
  IF(n % 7 = 0, NULL, 1 + n % 50),
  CONCAT(ELT(1 + n % 5, '/', '/products/', '/cart', '/orders/', '/search?q='), IF(n % 5 IN (1, 3), n % 997, IF(n % 5 = 4, ELT(1 + n % 4, 'shoes', 'bag', 'watch', '모자'), ''))),
  ELT(1 + n % 20, 200, 200, 200, 200, 200, 200, 200, 200, 200, 200, 200, 200, 200, 200, 200, 304, 304, 404, 404, 500),
  20 + (n * 37) % 1980,
  ELT(1 + n % 4, NULL, 'https://www.google.com/', 'https://news.ycombinator.com/', NULL),
  TIMESTAMP('2026-09-01') + INTERVAL n * 13 SECOND + INTERVAL (n % 1000) * 1000 MICROSECOND
FROM seq;
