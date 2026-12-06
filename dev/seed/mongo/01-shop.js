// Sample "shop" database for manual testing. Runs once (mongosh) into an empty volume.
const shop = db.getSiblingDB("shop");

const names = [
  "김민준",
  "이서연",
  "박지호",
  "최수아",
  "정도윤",
  "Alice",
  "Bob",
  "Carol",
  "Dave",
  "Eve",
];
const countries = ["KR", "US", "JP", "DE", "BR"];
const tagPool = ["vip", "beta", "whale", "new", "returning", "guild-master"];
const base = Date.parse("2026-01-01T00:00:00Z");
const minutes = (n) => n * 60 * 1000;

const users = [];
for (let i = 1; i <= 50; i++) {
  users.push({
    _id: new ObjectId(),
    userNo: NumberLong(i),
    guid: UUID(),
    email: `user${i}@example.com`,
    name: names[i % names.length],
    country: countries[i % countries.length],
    active: i % 7 !== 0,
    balance: NumberDecimal(((i * 37.11) % 1000).toFixed(2)),
    tags: tagPool.filter((_, t) => (i + t) % 3 === 0),
    profile: {
      level: NumberInt(1 + (i % 60)),
      exp: i * 1234.5,
      settings: { lang: i % 2 ? "ko" : "en", push: i % 3 !== 0 },
    },
    createdAt: new Date(base + minutes(i * 1931)),
    lastLoginAt:
      i % 4 === 0
        ? null
        : new Date(Date.parse("2026-11-01T00:00:00Z") + minutes(i * 613)),
  });
}
shop.users.insertMany(users);
shop.users.createIndex({ email: 1 }, { unique: true });

const products = [
  { sku: "W-001", name: "Iron Sword", price: "12.50" },
  { sku: "A-002", name: "미스릴 갑옷", price: "120.00" },
  { sku: "P-001", name: "Health Potion", price: "1.20" },
  { sku: "C-002", name: "벚꽃 날개", price: "19.99" },
  { sku: "G-002", name: "Gem Pack 550", price: "4.99" },
];
const statuses = ["pending", "paid", "shipped", "cancelled", "refunded"];
const cities = [
  { city: "Seoul", zip: "04524" },
  { city: "Tokyo", zip: "100-0001" },
  { city: "Berlin", zip: "10115" },
];

const orders = [];
for (let n = 1; n <= 300; n++) {
  const picked = products.filter((_, p) => (n + p) % 3 === 0);
  const items = picked.map((p, k) => ({
    sku: p.sku,
    name: p.name,
    qty: NumberInt(1 + ((n + k) % 3)),
    price: NumberDecimal(p.price),
  }));
  const total = picked.reduce(
    (s, p, k) => s + Number(p.price) * (1 + ((n + k) % 3)),
    0,
  );
  const status = statuses[n % statuses.length];
  orders.push({
    orderNo: NumberLong(100000 + n),
    userId: users[(n * 7) % users.length]._id,
    status,
    items,
    total: NumberDecimal(total.toFixed(2)),
    shipping: {
      method: n % 2 ? "standard" : "express",
      address: cities[n % cities.length],
    },
    paidAt:
      status === "pending"
        ? null
        : new Date(Date.parse("2026-06-01T00:00:00Z") + minutes(n * 173 + 5)),
    createdAt: new Date(Date.parse("2026-06-01T00:00:00Z") + minutes(n * 173)),
  });
}
shop.orders.insertMany(orders);
shop.orders.createIndex({ userId: 1, createdAt: -1 });

// Mirrors a typical game receipt collection: UUID ids, Long ids, a nested item object.
const guids = [UUID(), UUID(), UUID(), UUID(), UUID()];
const receipts = [];
for (let n = 1; n <= 68; n++) {
  receipts.push({
    _id: UUID(),
    guid: guids[n % guids.length],
    regionId: NumberLong(6),
    worldId: NumberLong(1 + (n % 2)),
    status: NumberInt(n % 5 === 0 ? 3 : 2),
    item: {
      code: ["gem_pack_100", "gem_pack_550", "starter_bundle"][n % 3],
      amount: NumberInt(1 + (n % 4)),
    },
    createdAt: new Date(
      Date.parse("2026-02-11T05:49:34.549Z") + minutes(n * 4),
    ),
  });
}
shop.cross_web_shop_receipts.insertMany(receipts);
shop.cross_web_shop_receipts.createIndex({ guid: 1, createdAt: -1 });

// 2000 docs with varying shapes and rarer BSON types; more than the 1000-row cap.
const events = [];
for (let n = 1; n <= 2000; n++) {
  const type = ["login", "purchase", "logout", "level_up"][n % 4];
  const doc = {
    type,
    userId: users[n % users.length]._id,
    at: new Date(Date.parse("2026-10-01T00:00:00Z") + minutes(n * 7)),
    client: {
      os: ["android", "ios", "pc"][n % 3],
      version: `1.${n % 10}.${n % 7}`,
    },
  };
  if (type === "purchase") doc.amount = NumberDecimal((n % 100) + ".99");
  if (type === "level_up") doc.level = NumberInt(n % 60);
  if (n % 50 === 0) doc.raw = BinData(0, "3q2+7w==");
  if (n % 100 === 0) doc.opTime = Timestamp({ t: 1764720000 + n, i: 1 });
  if (n % 250 === 0) doc.pattern = /^user\d+@example\.com$/i;
  events.push(doc);
}
shop.events.insertMany(events);

shop.createCollection("empty_collection");
