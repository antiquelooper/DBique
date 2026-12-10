# SQLite sample

`shop.sql` builds a small "shop" database to try DBique's SQLite support by hand. It has the same tables as the MySQL sample in `dev/seed/mysql/`: users, products, orders, order_items, events (5000 rows, more than one result page) and type_samples (one column per storage class, integers beyond 2^53, a column that mixes storage classes), plus the view `v_order_summary` and a trigger whose body holds several statements.

## Make `shop.db`

With the `sqlite3` command-line shell, from this folder:

```sh
sqlite3 shop.db < shop.sql
```

Without it, in DBique: add a SQLite connection, press **New…** to create an empty file, open a query tab on it, paste `shop.sql` and run all statements.

Load the script into a new, empty file only: it creates the tables, so a second run stops at the first `CREATE TABLE`. To start over, delete `shop.db` and make it again.

Do not commit the `.db` file.
