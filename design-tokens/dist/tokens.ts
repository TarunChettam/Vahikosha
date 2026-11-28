// Generated from design-tokens/tokens.json by scripts/build.mjs. Do not edit by hand.
export const tokens = {
  "brand": {
    "ledgerBlue": "#24458F",
    "nightNavy": "#14234B",
    "koshaGold": "#E9A51A",
    "pageCream": "#FFF5DF"
  },
  "color": {
    "light": {
      "primary": "#24458F",
      "primaryHover": "#1D3A7A",
      "primaryStrong": "#14234B",
      "onPrimary": "#FFFFFF",
      "accent": "#E9A51A",
      "accentText": "#8A5A00",
      "canvas": "#FFF5DF",
      "background": "#F7F8FA",
      "surface": "#FFFFFF",
      "surfaceElevated": "#FFFFFF",
      "surfaceSunken": "#EEF1F5",
      "border": "#DCE2EC",
      "borderStrong": "#B4BDCC",
      "text": "#172033",
      "textMuted": "#64708A",
      "textDisabled": "#9AA4B8",
      "success": "#067647",
      "successSurface": "#E7F6EE",
      "warning": "#B54708",
      "warningSurface": "#FEF3E2",
      "danger": "#C43D3D",
      "dangerSurface": "#FDECEC",
      "info": "#2766B2",
      "infoSurface": "#E8F0FA",
      "focus": "#24458F",
      "selected": "#E6ECF7",
      "sidebar": "#14234B",
      "onSidebar": "#E6EAF2",
      "sidebarActive": "#E9A51A"
    },
    "dark": {
      "primary": "#8FAAE6",
      "primaryHover": "#A8BDEC",
      "primaryStrong": "#C9D6F3",
      "onPrimary": "#0B1430",
      "accent": "#E9A51A",
      "accentText": "#F2C25C",
      "canvas": "#1A2238",
      "background": "#0E1424",
      "surface": "#161E33",
      "surfaceElevated": "#1E2740",
      "surfaceSunken": "#0B1020",
      "border": "#2C3754",
      "borderStrong": "#46536F",
      "text": "#E8ECF4",
      "textMuted": "#A3ADC2",
      "textDisabled": "#5F6A82",
      "success": "#4CC38A",
      "successSurface": "#0F2E22",
      "warning": "#F5A15A",
      "warningSurface": "#33220F",
      "danger": "#F28B8B",
      "dangerSurface": "#3A1717",
      "info": "#7FB0EE",
      "infoSurface": "#132840",
      "focus": "#8FAAE6",
      "selected": "#22305A",
      "sidebar": "#0B1020",
      "onSidebar": "#C9D1E2",
      "sidebarActive": "#E9A51A"
    }
  },
  "typography": {
    "fontFamily": {
      "sans": "'Inter Variable', Inter, 'Noto Sans', 'Noto Sans Kannada', 'Noto Sans Devanagari', 'Segoe UI', sans-serif",
      "mono": "'IBM Plex Mono', ui-monospace, Consolas, monospace"
    },
    "numeric": "tabular-nums",
    "styles": {
      "display": {
        "desktop": [
          30,
          36,
          600
        ],
        "mobile": [
          28,
          34,
          600
        ]
      },
      "pageTitle": {
        "desktop": [
          24,
          32,
          600
        ],
        "mobile": [
          22,
          28,
          600
        ]
      },
      "sectionTitle": {
        "desktop": [
          18,
          26,
          600
        ],
        "mobile": [
          18,
          24,
          600
        ]
      },
      "subsection": {
        "desktop": [
          16,
          24,
          600
        ],
        "mobile": [
          16,
          22,
          600
        ]
      },
      "body": {
        "desktop": [
          14,
          20,
          400
        ],
        "mobile": [
          16,
          24,
          400
        ]
      },
      "bodySmall": {
        "desktop": [
          13,
          18,
          400
        ],
        "mobile": [
          14,
          20,
          400
        ]
      },
      "label": {
        "desktop": [
          13,
          18,
          500
        ],
        "mobile": [
          14,
          20,
          500
        ]
      },
      "caption": {
        "desktop": [
          12,
          16,
          400
        ],
        "mobile": [
          12,
          16,
          400
        ]
      },
      "tableHeading": {
        "desktop": [
          12,
          16,
          600
        ],
        "mobile": [
          13,
          18,
          600
        ]
      },
      "tableData": {
        "desktop": [
          14,
          20,
          400
        ],
        "mobile": [
          15,
          20,
          400
        ]
      },
      "numeric": {
        "desktop": [
          14,
          20,
          500
        ],
        "mobile": [
          16,
          22,
          500
        ]
      }
    }
  },
  "spacingPx": {
    "0": 0,
    "1": 4,
    "2": 8,
    "3": 12,
    "4": 16,
    "5": 20,
    "6": 24,
    "8": 32,
    "10": 40,
    "12": 48,
    "16": 64
  },
  "radiusPx": {
    "xs": 4,
    "sm": 6,
    "md": 8,
    "lg": 12,
    "pill": 999
  },
  "sizePx": {
    "sidebar": 240,
    "sidebarCollapsed": 64,
    "header": 56,
    "contentMax": 1600,
    "controlDesktop": 36,
    "controlMobile": 48,
    "touchTargetMin": 44,
    "tableRowCompact": 36,
    "tableRowComfortable": 44,
    "dialogSm": 400,
    "dialogMd": 560,
    "dialogLg": 800,
    "iconSm": 16,
    "iconMd": 20,
    "iconLg": 24
  },
  "breakpointPx": {
    "sm": 600,
    "md": 960,
    "lg": 1280,
    "xl": 1600
  },
  "iconStroke": 1.75,
  "motion": {
    "fastMs": 120,
    "normalMs": 200,
    "slowMs": 320,
    "standardEasing": "cubic-bezier(0.2, 0, 0, 1)"
  }
} as const;
export type ColorToken = keyof typeof tokens.color.light;
