import { type ReactNode, useId } from "react";
import { type TextKey, t } from "../../lib/i18n";
import type { AcpAgent, AiSettings } from "../../lib/types";

type Preset = Exclude<AcpAgent, "custom">;

/** ACP agents offered as cards; the commands match `AcpAgent::PRESETS` in store.rs. */
export const AGENTS: {
  id: Preset;
  name: string;
  command: string;
  signIn: TextKey;
}[] = [
  {
    id: "codex",
    name: "ChatGPT (Codex)",
    command: "npx -y @agentclientprotocol/codex-acp@2.13.0",
    signIn: "ai.signInCodex",
  },
  {
    id: "claude",
    name: "Claude",
    command: "npx -y @agentclientprotocol/claude-agent-acp@0.115.1",
    signIn: "ai.signInClaude",
  },
  {
    id: "grok",
    name: "Grok",
    command: "npx -y @xai-official/grok@1.0.105 agent stdio",
    signIn: "ai.signInGrok",
  },
  {
    id: "omp",
    name: "OMP (Oh My Pi)",
    command: "omp acp",
    signIn: "ai.signInOmp",
  },
];

/** Short name of the active provider, for headers. */
export function providerLabel(s: AiSettings): string {
  if (s.provider === "openai") return s.model || t("ai.openaiApi");
  return AGENTS.find((a) => a.id === s.acpAgent)?.name ?? t("ai.customAgent");
}

/** A text where `backticked` parts are code. */
export function withCode(text: string): ReactNode {
  return text
    .split("`")
    .map((part, i) => (i % 2 ? <code key={part}>{part}</code> : part));
}

// Official ACP registry icons (cdn.agentclientprotocol.com/registry/v1/latest/<id>.svg),
// inlined because the CSP allows no remote images.
const LOGOS: Record<
  Exclude<Preset, "omp">,
  { viewBox: string; d: string; color?: string }
> = {
  codex: {
    viewBox: "0 0 24 24",
    d: "M22.282 9.821a5.985 5.985 0 0 0-.516-4.91 6.046 6.046 0 0 0-6.51-2.9A6.065 6.065 0 0 0 4.981 4.18a5.985 5.985 0 0 0-3.998 2.9 6.046 6.046 0 0 0 .743 7.097 5.98 5.98 0 0 0 .51 4.911 6.051 6.051 0 0 0 6.515 2.9A5.985 5.985 0 0 0 13.26 24a6.056 6.056 0 0 0 5.772-4.206 5.99 5.99 0 0 0 3.997-2.9 6.056 6.056 0 0 0-.747-7.073zM13.26 22.43a4.476 4.476 0 0 1-2.876-1.04l.141-.081 4.779-2.758a.795.795 0 0 0 .392-.681v-6.737l2.02 1.168a.071.071 0 0 1 .038.052v5.583a4.504 4.504 0 0 1-4.494 4.494zM3.6 18.304a4.47 4.47 0 0 1-.535-3.014l.142.085 4.783 2.759a.771.771 0 0 0 .78 0l5.843-3.369v2.332a.08.08 0 0 1-.033.062L9.74 19.95a4.5 4.5 0 0 1-6.14-1.646zM2.34 7.896a4.485 4.485 0 0 1 2.366-1.973V11.6a.766.766 0 0 0 .388.676l5.815 3.355-2.02 1.168a.076.076 0 0 1-.071 0l-4.83-2.786A4.504 4.504 0 0 1 2.34 7.872zm16.597 3.855l-5.833-3.387L15.119 7.2a.076.076 0 0 1 .071 0l4.83 2.791a4.494 4.494 0 0 1-.676 8.105v-5.678a.79.79 0 0 0-.407-.667zm2.01-3.023l-.141-.085-4.774-2.782a.776.776 0 0 0-.785 0L9.409 9.23V6.897a.066.066 0 0 1 .028-.061l4.83-2.787a4.5 4.5 0 0 1 6.68 4.66zm-12.64 4.135l-2.02-1.164a.08.08 0 0 1-.038-.057V6.075a4.5 4.5 0 0 1 7.375-3.453l-.142.08L8.704 5.46a.795.795 0 0 0-.393.681zm1.097-2.365l2.602-1.5 2.607 1.5v2.999l-2.597 1.5-2.607-1.5z",
  },
  claude: {
    viewBox: "0 0 1200 1200",
    d: "M234 800L469 669L473 657L469 651L457 651L418 648L284 645L168 640L55 634L27 628L0 593L3 575L27 559L61 562L136 567L249 575L332 580L453 593L473 593L475 585L469 580L464 575L346 496L220 412L153 364L117 339L99 316L91 266L124 230L168 233L179 236L223 270L318 344L442 435L460 450L467 445L468 441L460 427L393 306L321 182L289 131L280 100 C 277 87 275 77 275 64L312 13L333 7L382 13L403 31L434 102L484 213L561 363L584 408L596 449L600 462L608 462L608 455L615 370L626 266L638 132L642 94L660 48L698 24L727 38L750 72L747 94L733 186L705 331L687 427L698 427L710 415L758 350L841 247L877 207L919 162L946 140L998 140L1035 196L1018 254L966 321L922 378L859 463L820 530L823 536L833 535L975 505L1051 491L1143 475L1184 494L1189 514L1172 554L1075 578L960 601L789 642L787 643L789 646L866 654L899 655L980 655L1130 667L1169 693L1193 724L1189 748L1128 779L1047 760L857 715L791 698L782 698L782 704L837 757L936 847L1061 963L1067 991L1051 1014L1034 1012L925 929L883 892L787 811L780 811L780 820L803 852L919 1027L925 1081L917 1099L886 1109L853 1103L785 1007L715 900L658 803L651 807L617 1168L602 1186L566 1200L535 1177L519 1140L535 1067L555 971L570 895L585 800L593 769L592 767L586 768L514 865L406 1012L320 1104L300 1112L264 1093L267 1060L287 1031L406 880L477 787L524 732L523 725L521 725L205 929L149 937L125 914L128 877L139 865L234 800L234 800Z",
    color: "#d97757",
  },
  grok: {
    viewBox: "0 0 16 16",
    d: "M0.584,14.925 L0.833,14.663 C2.004,13.43 3.168,12.208 2.458,10.481 C1.508,8.17 2.061,5.462 3.821,3.701 C5.649,1.871 8.343,1.41 10.593,2.337 C11.091,2.522 11.524,2.785 11.863,3.03 L9.984,3.898 C8.235,3.164 6.231,3.664 5.008,4.888 C3.354,6.543 3.02,9.412 4.958,11.266 L-0.335,16 C-0.066,15.63 0.254,15.276 0.584,14.925 Z M14.039,2.288 L16.332,0 L16.208,0.172 C14.466,2.574 13.615,3.749 14.298,6.688 C14.764,8.684 14.261,10.903 12.635,12.53 C10.586,14.583 7.307,15.04 4.606,13.192 L6.489,12.319 C8.213,12.997 10.098,12.699 11.454,11.343 C12.809,9.986 13.113,8.009 12.432,6.365 C12.303,6.053 11.914,5.975 11.643,6.175 L6.102,10.27 L14.039,2.288 Z",
  },
};

const GLYPHS = {
  custom: "M2.5 3.5h11v9h-11zM5 6.5l2 1.5-2 1.5M8.5 10h2.5",
  openai:
    "M6.5 9.5l3-3M7 4.5l1-1a2.5 2.5 0 0 1 3.5 3.5l-1 1M9 11.5l-1 1a2.5 2.5 0 0 1-3.5-3.5l1-1",
};

/** 16px provider mark: registry logos for the presets, OMP's own π mark, glyphs otherwise. */
export function AgentLogo({ agent }: { agent: AcpAgent | "openai" }) {
  // OMP is not in the ACP registry; this is its brand mark as T3 Code draws it. The gradient is
  // OMP's brand color, so it stays; the id is per instance because ids are document-wide.
  const gradient = `${useId()}-omp`;
  if (agent === "omp") {
    return (
      <svg
        className="agent-logo"
        width="16"
        height="16"
        viewBox="12 14 40 44"
        aria-hidden="true"
      >
        <defs>
          <linearGradient id={gradient} x1="0" y1="0" x2="1" y2="1">
            <stop offset="0" stopColor="#ed4abf" />
            <stop offset=".5" stopColor="#9b4dff" />
            <stop offset="1" stopColor="#5ad8e6" />
          </linearGradient>
        </defs>
        <path
          fill={`url(#${gradient})`}
          d="M14 16h36v8H40v32h-8V24h-6v22h-8V24h-4z"
        />
      </svg>
    );
  }
  if (agent === "custom" || agent === "openai") {
    return (
      <svg
        className="agent-logo"
        width="16"
        height="16"
        viewBox="0 0 16 16"
        fill="none"
        stroke="currentColor"
        strokeWidth="1.3"
        strokeLinecap="round"
        strokeLinejoin="round"
        aria-hidden="true"
      >
        <path d={GLYPHS[agent]} />
      </svg>
    );
  }
  const logo = LOGOS[agent];
  return (
    <svg
      className="agent-logo"
      width="16"
      height="16"
      viewBox={logo.viewBox}
      fill={logo.color ?? "currentColor"}
      aria-hidden="true"
    >
      <path d={logo.d} />
    </svg>
  );
}
