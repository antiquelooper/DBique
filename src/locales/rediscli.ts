// Redis CLI: the query tab of a Redis connection.
export const en = {
  "rediscli.title": "Redis CLI",
  "rediscli.placeholder":
    "Type a command, e.g. GET mykey ({run} runs · {newline} adds a line)",
  "rediscli.keys":
    "{prev} {next} history · {search} search · {complete} complete · {clear} clear",
  "rediscli.clearTip": "Clear the screen",
  "rediscli.running": "Running…",
  "rediscli.ms": "{n} ms",
  "rediscli.loadMore": "Load more",
  "rediscli.loadMoreTip": "Fetch the next page",
  "rediscli.showAll": "Show all",
  "rediscli.hidden": "… {n} more items",
  "rediscli.showTable": "Show as table",
  "rediscli.showText": "Show as text",
  "rediscli.truncated": "Only the first {n} items were fetched",
  "rediscli.skipped": "Stopped at the first error; {n} more lines were not run",
  "rediscli.completions": "Completions",
  "rediscli.search": "reverse search",
  "rediscli.searchPlaceholder": "Search the history",
  "rediscli.noMatch": "No match",
  "rediscli.notKey": '"{name}" is not a key in db{db}',
  "rediscli.showCommand": "Show command",
  "rediscli.commandCopied": "the read command",
} as const;

export const ko: Record<keyof typeof en, string> = {
  "rediscli.title": "Redis CLI",
  "rediscli.placeholder":
    "명령을 입력하세요. 예: GET mykey ({run} 실행 · {newline} 줄바꿈)",
  "rediscli.keys":
    "{prev} {next} 기록 · {search} 검색 · {complete} 완성 · {clear} 지우기",
  "rediscli.clearTip": "화면 지우기",
  "rediscli.running": "실행 중…",
  "rediscli.ms": "{n} ms",
  "rediscli.loadMore": "더 불러오기",
  "rediscli.loadMoreTip": "다음 페이지를 가져옵니다",
  "rediscli.showAll": "모두 보기",
  "rediscli.hidden": "… 항목 {n}개 더",
  "rediscli.showTable": "표로 보기",
  "rediscli.showText": "텍스트로 보기",
  "rediscli.truncated": "앞의 {n}개만 가져왔습니다",
  "rediscli.skipped":
    "첫 오류에서 멈췄습니다. 나머지 {n}줄은 실행하지 않았습니다",
  "rediscli.completions": "완성 후보",
  "rediscli.search": "역방향 검색",
  "rediscli.searchPlaceholder": "기록 검색",
  "rediscli.noMatch": "일치하는 명령이 없습니다",
  "rediscli.notKey": 'db{db}에 "{name}" 키가 없습니다',
  "rediscli.showCommand": "명령 보기",
  "rediscli.commandCopied": "조회 명령",
};
