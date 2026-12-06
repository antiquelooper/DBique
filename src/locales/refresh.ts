// Auto refresh of the monitoring panels.
export const en = {
  "refresh.auto": "Auto refresh",
  "refresh.interval": "Refresh interval",
  "refresh.seconds": "every {n} s",
  "refresh.minutes": "every {n} min",
} as const;

export const ko: Record<keyof typeof en, string> = {
  "refresh.auto": "자동 새로 고침",
  "refresh.interval": "새로 고침 간격",
  "refresh.seconds": "{n}초마다",
  "refresh.minutes": "{n}분마다",
};
