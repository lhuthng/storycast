export interface EngineItem {
  id: string;
  languages: string[];
  tags: string[];
  summary: string;
  covers: string[];
  limits?: string;
}

export interface AdapterItem {
  id: string;
  language: string;
  summary: string;
  covers: string[];
  limits?: string;
}

export interface ScriptItem {
  id: string;
  summary: string;
  covers: string[];
  args: string[];
  limits?: string;
}

export interface Catalog {
  engines: EngineItem[];
  adapters: AdapterItem[];
  scripts: ScriptItem[];
  soundPacks: string[];
}

export const REGISTRY_INDEX_URL = 'https://storycast-presets.huuthangle.site/index.json';

// Offline fallback aligned with origins/ and library/scripts/ manifests.
export const FALLBACK_CATALOG: Catalog = {
  engines: [
    {
      id: 'chatterbox',
      languages: ['en-US'],
      tags: ['onnx', 'cpu', 'local', 'expressive', 'heavy'],
      summary: 'Expressive local ONNX TTS with mood controls.',
      covers: ['mood-to-expression mapping', 'punctuation and symbol sanitization', 'duration gate'],
      limits: 'CPU ONNX only (no CUDA/MLX); higher RAM and slower per take.',
    },
    {
      id: 'pocket',
      languages: ['en-US'],
      tags: ['onnx', 'cpu', 'local', 'fast', 'light'],
      summary: 'Lightweight local ONNX TTS for fast, low-RAM synthesis.',
      covers: ['zero-Python local ONNX synthesis', 'low RAM footprint'],
      limits: 'CPU ONNX only (no CUDA/MLX); less expressive than chatterbox.',
    },
    {
      id: 'kokoro',
      languages: ['en-US', 'en-GB'],
      tags: ['python', 'cpu', 'fast'],
      summary: 'Fast lightweight English TTS via a Python driver.',
      covers: ['en-US and en-GB presets', 'fast CPU synthesis'],
      limits: 'Requires Python/uv driver; CPU only (no CUDA/MLX).',
    },
    {
      id: 'vieneu',
      languages: ['vi-VN'],
      tags: ['onnx', 'cpu', 'local'],
      summary: 'Vietnamese local ONNX TTS with phonetic dictionary and sound-tag rewriting.',
      covers: [
        'vi-VN phoneme dictionary (sea-g2p)',
        'laughs/sighs/throat-clear tag rewriting',
        'zero-Python local ONNX synthesis',
      ],
      limits: 'CPU ONNX only (no CUDA/MLX).',
    },
  ],
  adapters: [
    {
      id: 'en-US',
      language: 'en-US',
      summary: 'Base English vocabulary and text normalization.',
      covers: ['English vocabulary normalization'],
    },
    {
      id: 'system-en-US',
      language: 'en-US',
      summary: 'LitRPG and game-system status voice rules for English.',
      covers: [
        'Race/Name/Owner/HP/MP/Title/Level/Skill/Quest status readouts',
        'dedicated System voice entity hint',
        'splitting system notifications onto their own spoken lines',
      ],
    },
    {
      id: 'fantasy-isekai-en-US',
      language: 'en-US',
      summary: 'English fantasy and isekai rules across translation, digest, and sound.',
      covers: [
        'fantasy/isekai terminology and translation fidelity',
        'bible titles, races, and skills',
        'dialogue/thought attribution and dramatic staging moods',
        'fantasy/isekai sound cue validation',
      ],
    },
    {
      id: 'vi-VN',
      language: 'vi-VN',
      summary: 'Base Vietnamese prose repair, honorific attribution, and pacing rules.',
      covers: [
        'Vietnamese diacritic and punctuation cleanup',
        'pronoun, honorific, and title speaker attribution',
        'bible name/title extraction and natural dialogue pacing',
      ],
    },
    {
      id: 'system-vi-VN',
      language: 'vi-VN',
      summary: 'LitRPG and game-system status voice rules for Vietnamese.',
      covers: [
        'Vietnamese status panels and skill notifications',
        'dedicated Hệ thống voice entity hint',
        'distinct staging for system notifications',
      ],
    },
    {
      id: 'xianxia-vi-VN',
      language: 'vi-VN',
      summary: 'Vietnamese xianxia cultivation realms, sects, dramatic staging, and combat cues.',
      covers: [
        'cultivation realms, sects, and titles in the bible',
        'xianxia dramatic dialogue moods',
        'cultivation and combat sound cue validation',
      ],
    },
  ],
  scripts: [
    {
      id: 'relibrary',
      summary: 'Re:Library web novel crawler (volumes/sections + chapter prose).',
      covers: [
        'relibrary.net book index pages',
        'volume/section grouping into Book.tree',
        'chapter title and prose extraction',
      ],
      args: ['crawl.site (book index URL)'],
      limits: 'Public static HTML only; no login or anti-bot bypass.',
    },
    {
      id: 'storya',
      summary: 'Storya web novel crawler (table of contents + chapter extraction).',
      covers: [
        'Storya paginated table-of-contents discovery',
        'chapter number, title, and prose extraction',
      ],
      args: ['crawl.site (book table-of-contents URL)'],
      limits: 'Public HTML pages only; no login or paywall.',
    },
  ],
  soundPacks: [
    'common',
    'arcane',
    'beastkin',
    'court-mystery',
    'craft',
    'dark-fantasy',
    'dungeon',
    'high-seas',
    'isekai',
    'magic',
    'royal-court',
    'sacred',
    'weapons',
    'xianxia',
  ],
};

interface R2PackEntry {
  id: string;
  kind: string;
  language?: string | null;
  tags?: string[];
  summary?: string | null;
  covers?: string[];
  args?: string[];
  limits?: string | null;
}

export async function loadLiveCatalog(): Promise<{ catalog: Catalog; live: boolean }> {
  try {
    const res = await fetch(REGISTRY_INDEX_URL, { headers: { Accept: 'application/json' } });
    if (!res.ok) return { catalog: FALLBACK_CATALOG, live: false };
    const data = (await res.json()) as { packs?: R2PackEntry[] };
    const entries = Array.isArray(data.packs) ? data.packs : [];

    const soundPacks = new Set(FALLBACK_CATALOG.soundPacks);
    const enginesById = new Map(FALLBACK_CATALOG.engines.map((e) => [e.id, { ...e }]));
    const adaptersById = new Map(FALLBACK_CATALOG.adapters.map((a) => [a.id, { ...a }]));
    const scriptsById = new Map(FALLBACK_CATALOG.scripts.map((s) => [s.id, { ...s }]));

    for (const p of entries) {
      if (p.kind === 'packs') {
        soundPacks.add(p.id);
      } else if (p.kind === 'engines') {
        const prev = enginesById.get(p.id);
        enginesById.set(p.id, {
          id: p.id,
          languages: p.language ? [p.language] : (prev?.languages ?? ['multi']),
          tags: p.tags?.length ? p.tags : (prev?.tags ?? []),
          summary: p.summary || prev?.summary || 'Registry TTS engine.',
          covers: p.covers?.length ? p.covers : (prev?.covers ?? []),
          limits: p.limits ?? prev?.limits,
        });
      } else if (p.kind === 'adapters') {
        const prev = adaptersById.get(p.id);
        adaptersById.set(p.id, {
          id: p.id,
          language: p.language ?? prev?.language ?? 'multi',
          summary: p.summary || prev?.summary || 'Registry language/genre adapter.',
          covers: p.covers?.length ? p.covers : (prev?.covers ?? []),
          limits: p.limits ?? prev?.limits,
        });
      } else if (p.kind === 'scripts' && p.id !== 'core') {
        const prev = scriptsById.get(p.id);
        scriptsById.set(p.id, {
          id: p.id,
          summary: p.summary || prev?.summary || 'Registry crawler/script package.',
          covers: p.covers?.length ? p.covers : (prev?.covers ?? []),
          args: p.args?.length ? p.args : (prev?.args ?? ['crawl.site (book index URL)']),
          limits: p.limits ?? prev?.limits,
        });
      }
    }

    return {
      live: true,
      catalog: {
        engines: [...enginesById.values()],
        adapters: [...adaptersById.values()],
        scripts: [...scriptsById.values()],
        soundPacks: [...soundPacks].sort(),
      },
    };
  } catch {
    return { catalog: FALLBACK_CATALOG, live: false };
  }
}
