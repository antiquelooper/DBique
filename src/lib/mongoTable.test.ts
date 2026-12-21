// Run with `pnpm test`.
import assert from "node:assert/strict";
import { test } from "node:test";
import { mongoRows } from "./mongoTable.ts";

test("columns come from the backend; a missing field is null and nested order is kept", () => {
  // The backend's columns_are_union_of_keys_in_first_seen_order, from the canonical documents.
  const columns = ["_id", "name", "extra", "big", "nested"];
  const rows = mongoRows(columns, [
    { _id: { $numberInt: "1" }, name: "a" },
    { _id: { $numberInt: "2" }, extra: true, name: "b" },
    {
      big: { $numberLong: "9007199254740993" },
      nested: { z: { $numberInt: "1" }, a: { $numberInt: "2" } },
    },
  ]);
  assert.deepEqual(rows[0], [1, "a", null, null, null]);
  assert.deepEqual(rows[1], [2, "b", true, null, null]);
  assert.equal(rows[2][3], "9007199254740993");
  assert.equal(JSON.stringify(rows[2][4]), '{"z":1,"a":2}');
});

test("every BSON type becomes the cell the backend gives it", () => {
  // Printed by the backend: one document as canonical Extended JSON, and its table cells.
  const canonical = JSON.parse(
    '{"_id":{"$oid":"65a1b2c3d4e5f60718293a4b"},"name":"Ann \\"A\\" Lee","age":{"$numberInt":"31"},"big":{"$numberLong":"9007199254740993"},"score":{"$numberDouble":"1.5"},"at":{"$date":{"$numberLong":"1704164645000"}},"tags":["x","y"],"profile":{"level":{"$numberInt":"3"},"ok":true,"none":null},"raw":{"$binary":{"base64":"AQID","subType":"00"}},"small":{"$numberLong":"5"},"negBig":{"$numberLong":"-9007199254740993"},"edge":{"$numberLong":"9007199254740992"},"whole":{"$numberDouble":"2.0"},"negZero":{"$numberDouble":"-0.0"},"nan":{"$numberDouble":"NaN"},"inf":{"$numberDouble":"-Infinity"},"tiny":5e-324,"before1970":{"$date":{"$numberLong":"-1"}},"after9999":{"$date":{"$numberLong":"253402300800000"}},"millis":{"$date":{"$numberLong":"1704164645120"}},"dec":{"$numberDecimal":"1.50"},"ts":{"$timestamp":{"t":7,"i":3}},"re":{"$regularExpression":{"pattern":"^a","options":"im"}},"code":{"$code":"x()"},"sym":{"$symbol":"s"},"undef":{"$undefined":true},"min":{"$minKey":1},"max":{"$maxKey":1},"deep":[{"n":{"$numberLong":"9007199254740993"},"at":{"$date":{"$numberLong":"0"}}}]}',
  );
  const cells = JSON.parse(
    '[{"$oid":"65a1b2c3d4e5f60718293a4b"},"Ann \\"A\\" Lee",31,"9007199254740993",1.5,{"$date":"2024-01-02T03:04:05Z"},["x","y"],{"level":3,"ok":true,"none":null},{"$binary":{"base64":"AQID","subType":"00"}},5,"-9007199254740993",9007199254740992,2.0,-0.0,{"$numberDouble":"NaN"},{"$numberDouble":"-Infinity"},5e-324,{"$date":{"$numberLong":"-1"}},{"$date":{"$numberLong":"253402300800000"}},{"$date":"2024-01-02T03:04:05.12Z"},{"$numberDecimal":"1.50"},{"$timestamp":{"t":7,"i":3}},{"$regularExpression":{"pattern":"^a","options":"im"}},{"$code":"x()"},{"$symbol":"s"},{"$undefined":true},{"$minKey":1},{"$maxKey":1},[{"n":"9007199254740993","at":{"$date":"1970-01-01T00:00:00Z"}}]]',
  );
  assert.deepStrictEqual(mongoRows(Object.keys(canonical), [canonical]), [
    cells,
  ]);
});
