// SQLite database tools: database info, integrity check, vacuum, optimize, backup, schema compare.
export const en = {
  "sqlitedb.infoTab": "{conn}: database info",
  "sqlitedb.integrityCheck": "Integrity check",
  "sqlitedb.checking": "Checking “{name}”…",
  "sqlitedb.checkOk": "“{name}”: integrity check found no problems",
  "sqlitedb.checkFailed": "Integrity check of “{name}” failed",

  "sqlitedb.compare": "Compare with…",
  "sqlitedb.notSynced":
    "Not synced: rows, virtual tables. A table ALTER TABLE cannot change is rebuilt: its rows are copied into a new table.",

  "sqlitedb.backup": "Backup…",
  "sqlitedb.backupDialog": "Save backup",
  "sqlitedb.backingUp": "Backing up “{name}”…",
  "sqlitedb.backedUp": "Backed up “{name}” ({size}) to {path}",
  "sqlitedb.backupFailed": "Backup of “{name}” failed",

  "sqlitedb.dumpPartialHint":
    "Views are left out. Indexes and triggers follow their tables.",
  "sqlitedb.dumpDataOnlyHint":
    "No CREATE, indexes, views or triggers. Load it into tables that exist; their triggers run.",
  "sqlitedb.restoreOutside":
    "Not run: the file's BEGIN/COMMIT, ATTACH, DETACH, VACUUM, PRAGMA writable_schema",
  "sqlitedb.restoreHint":
    "One transaction: if a statement fails or you cancel, nothing changes.",
  "sqlitedb.nothingChanged": "Nothing was changed.",
  "sqlitedb.tableGone": "Table {name} does not exist; choose the tables again",

  "sqlitedb.vacuum": "Vacuum…",
  "sqlitedb.vacuumTitle": "Vacuum",
  "sqlitedb.vacuumText":
    "Rebuilds “{name}” without its free pages. Other programs cannot write to it meanwhile; a large file takes long and needs up to twice its size in free disk space.",
  "sqlitedb.vacuuming": "Vacuuming “{name}”…",
  "sqlitedb.vacuumed": "Vacuumed “{name}”",
  "sqlitedb.vacuumFailed": "Vacuum of “{name}” failed",

  "sqlitedb.optimize": "Optimize…",
  "sqlitedb.optimizeTitle": "Optimize",
  "sqlitedb.optimizeText":
    "Runs PRAGMA optimize on “{name}”: tables whose statistics are missing or old are analyzed again for the query planner.",
  "sqlitedb.optimizing": "Optimizing “{name}”…",
  "sqlitedb.optimized": "Optimized “{name}”",
  "sqlitedb.optimizeFailed": "Optimize of “{name}” failed",

  "sqlitedb.copyPath": "Copy path",
  "sqlitedb.pathWhat": "path",
  "sqlitedb.file": "File",
  "sqlitedb.sizeSub": "{n} pages of {size}",
  "sqlitedb.free": "Free pages",
  "sqlitedb.indexes": "Indexes",
  "sqlitedb.triggers": "Triggers",
  "sqlitedb.version": "SQLite",
  "sqlitedb.versionSub": "the library DBique uses",
  "sqlitedb.pragmas": "PRAGMA",
};

export const ko: Record<keyof typeof en, string> = {
  "sqlitedb.infoTab": "{conn}: 데이터베이스 정보",
  "sqlitedb.integrityCheck": "무결성 검사",
  "sqlitedb.checking": "“{name}” 검사 중…",
  "sqlitedb.checkOk": "“{name}”: 무결성 검사에서 문제를 찾지 못했습니다",
  "sqlitedb.checkFailed": "“{name}” 무결성 검사에 실패했습니다",

  "sqlitedb.compare": "다른 데이터베이스와 비교…",
  "sqlitedb.notSynced":
    "동기화하지 않음: 행, 가상 테이블. ALTER TABLE로 바꿀 수 없는 테이블은 새 테이블에 행을 옮겨 다시 만듭니다.",

  "sqlitedb.backup": "백업…",
  "sqlitedb.backupDialog": "백업 저장",
  "sqlitedb.backingUp": "“{name}” 백업 중…",
  "sqlitedb.backedUp": "“{name}”({size})을(를) {path}에 백업했습니다",
  "sqlitedb.backupFailed": "“{name}” 백업에 실패했습니다",

  "sqlitedb.dumpPartialHint":
    "뷰는 넣지 않습니다. 인덱스와 트리거는 고른 테이블의 것만 넣습니다.",
  "sqlitedb.dumpDataOnlyHint":
    "CREATE, 인덱스, 뷰, 트리거는 없습니다. 이미 있는 테이블에 불러오세요. 그 테이블의 트리거는 실행됩니다.",
  "sqlitedb.restoreOutside":
    "실행하지 않음: 파일의 BEGIN/COMMIT, ATTACH, DETACH, VACUUM, PRAGMA writable_schema",
  "sqlitedb.restoreHint":
    "한 트랜잭션입니다. 문장이 실패하거나 취소하면 아무것도 바뀌지 않습니다.",
  "sqlitedb.nothingChanged": "아무것도 바뀌지 않았습니다.",
  "sqlitedb.tableGone": "테이블 {name}이(가) 없습니다. 테이블을 다시 고르세요",

  "sqlitedb.vacuum": "Vacuum…",
  "sqlitedb.vacuumTitle": "Vacuum",
  "sqlitedb.vacuumText":
    "빈 페이지를 빼고 “{name}”을(를) 다시 씁니다. 그동안 다른 프로그램은 쓸 수 없고, 큰 파일은 오래 걸리며 파일 크기의 두 배까지 디스크 여유 공간이 필요합니다.",
  "sqlitedb.vacuuming": "“{name}” Vacuum 중…",
  "sqlitedb.vacuumed": "“{name}” Vacuum을 마쳤습니다",
  "sqlitedb.vacuumFailed": "“{name}” Vacuum에 실패했습니다",

  "sqlitedb.optimize": "최적화…",
  "sqlitedb.optimizeTitle": "최적화",
  "sqlitedb.optimizeText":
    "“{name}”에 PRAGMA optimize를 실행합니다. 통계가 없거나 오래된 테이블을 쿼리 플래너를 위해 다시 분석합니다.",
  "sqlitedb.optimizing": "“{name}” 최적화 중…",
  "sqlitedb.optimized": "“{name}” 최적화를 마쳤습니다",
  "sqlitedb.optimizeFailed": "“{name}” 최적화에 실패했습니다",

  "sqlitedb.copyPath": "경로 복사",
  "sqlitedb.pathWhat": "경로",
  "sqlitedb.file": "파일",
  "sqlitedb.sizeSub": "{size} 페이지 {n}개",
  "sqlitedb.free": "빈 페이지",
  "sqlitedb.indexes": "인덱스",
  "sqlitedb.triggers": "트리거",
  "sqlitedb.version": "SQLite",
  "sqlitedb.versionSub": "DBique가 쓰는 라이브러리",
  "sqlitedb.pragmas": "PRAGMA",
};
