// Fixed vocabularies of the completion providers.

const list = (words: string) => words.trim().split(/\s*,\s*/);

export const SQL_KEYWORDS = list(`
SELECT, FROM, WHERE, GROUP BY, ORDER BY, HAVING, LIMIT, OFFSET, DISTINCT, AS, ON, USING, JOIN, INNER JOIN,
LEFT JOIN, RIGHT JOIN, CROSS JOIN, NATURAL JOIN, UNION, UNION ALL, AND, OR, NOT, IN, EXISTS, BETWEEN, LIKE,
REGEXP, IS NULL, IS NOT NULL, NULL, TRUE, FALSE, ASC, DESC, CASE, WHEN, THEN, ELSE, END, WITH, INSERT INTO,
REPLACE INTO, VALUES, ON DUPLICATE KEY UPDATE, UPDATE, SET, DELETE FROM, CREATE TABLE, CREATE INDEX,
CREATE VIEW, CREATE DATABASE, ALTER TABLE, ADD COLUMN, DROP TABLE, DROP COLUMN, DROP INDEX, DROP DATABASE,
TRUNCATE TABLE, RENAME TABLE, SHOW TABLES, SHOW DATABASES, SHOW COLUMNS FROM, SHOW CREATE TABLE, DESCRIBE,
EXPLAIN, USE, BEGIN, COMMIT, ROLLBACK, FOR UPDATE, PRIMARY KEY, FOREIGN KEY, REFERENCES, AUTO_INCREMENT,
DEFAULT, UNIQUE, OVER, PARTITION BY
`);

export const SQL_FUNCTIONS = list(`
COUNT, SUM, AVG, MIN, MAX, GROUP_CONCAT, IFNULL, COALESCE, NULLIF, IF, CONCAT, CONCAT_WS, SUBSTRING, LENGTH,
CHAR_LENGTH, UPPER, LOWER, TRIM, LTRIM, RTRIM, REPLACE, LEFT, RIGHT, LPAD, RPAD, INSTR, ROUND, FLOOR, CEIL, ABS,
MOD, POW, SQRT, RAND, NOW, CURDATE, CURTIME, CURRENT_TIMESTAMP, DATE, TIME, DATE_FORMAT, DATE_ADD, DATE_SUB,
DATEDIFF, TIMESTAMPDIFF, YEAR, MONTH, DAY, HOUR, MINUTE, SECOND, UNIX_TIMESTAMP, FROM_UNIXTIME, STR_TO_DATE,
CAST, CONVERT, JSON_EXTRACT, JSON_UNQUOTE, JSON_OBJECT, JSON_ARRAY, JSON_CONTAINS, ROW_NUMBER, RANK, DENSE_RANK,
LAG, LEAD, FIRST_VALUE, LAST_VALUE, UUID, LAST_INSERT_ID, DATABASE, VERSION, FOUND_ROWS, ROW_COUNT
`);

// MongoDB shell.

export const DB_METHODS = list(`
getCollection, getCollectionNames, createCollection, runCommand, stats, dropDatabase, adminCommand, getName
`);

export const COLLECTION_METHODS = list(`
find, findOne, aggregate, countDocuments, estimatedDocumentCount, distinct, insertOne, insertMany, updateOne,
updateMany, replaceOne, deleteOne, deleteMany, findOneAndUpdate, findOneAndReplace, findOneAndDelete, bulkWrite,
createIndex, dropIndex, getIndexes, drop, renameCollection, stats
`);

export const CURSOR_METHODS = list(`
sort, limit, skip, projection, hint, collation, count, explain, toArray, pretty, batchSize, maxTimeMS,
allowDiskUse, forEach, map
`);

// Operators and stages (the part after `$`).

/** Keys of a query object that are not field names. */
export const QUERY_OPERATORS = list(
  `$and, $or, $nor, $expr, $text, $where, $comment, $jsonSchema`,
);

/** Keys of the object that is a field's value in a query. */
export const FIELD_OPERATORS = list(`
$eq, $ne, $gt, $gte, $lt, $lte, $in, $nin, $exists, $type, $regex, $options, $not, $mod, $all, $size,
$elemMatch, $geoWithin, $geoIntersects, $near, $nearSphere
`);

export const UPDATE_OPERATORS = list(`
$set, $unset, $inc, $mul, $min, $max, $rename, $setOnInsert, $currentDate, $push, $pull, $pop, $pullAll,
$addToSet, $bit
`);

export const PIPELINE_STAGES = list(`
$match, $group, $project, $sort, $limit, $skip, $unwind, $lookup, $addFields, $set, $unset, $count, $facet,
$bucket, $bucketAuto, $sample, $sortByCount, $replaceRoot, $replaceWith, $out, $merge, $unionWith,
$graphLookup, $geoNear, $redact, $densify, $fill, $setWindowFields, $collStats, $indexStats
`);
