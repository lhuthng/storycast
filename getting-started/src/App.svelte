<script lang="ts">
  import { onMount } from 'svelte';
  import { draw } from 'svelte/transition';
  import { prefersReducedMotion } from 'svelte/motion';
  import { FALLBACK_CATALOG, loadLiveCatalog, type Catalog } from './data/catalog';
  import { buildSetupPrompt, type SetupInput } from './lib/prompt';

  const SOURCE_LANGUAGES = [
    { value: 'en', label: 'English (en)' },
    { value: 'vi', label: 'Vietnamese (vi)' },
    { value: 'ja', label: 'Japanese (ja)' },
    { value: 'zh', label: 'Chinese (zh)' },
    { value: 'ko', label: 'Korean (ko)' },
    { value: 'other', label: 'Other' },
  ];

  const TARGET_LANGUAGES = [
    { value: 'en-US', label: 'English (en-US)' },
    { value: 'vi-VN', label: 'Vietnamese (vi-VN)' },
  ];

  const COMPUTE_OPTIONS = [
    { id: 'cpu', label: 'CPU only (laptop / VPS)' },
    { id: 'mlx', label: 'Apple Silicon (MLX / CoreML)' },
    { id: 'cuda', label: 'NVIDIA GPU (CUDA)' },
    { id: 'cloud', label: 'Cloud TTS API' },
  ];

  let mounted = $state(false);
  let reducedMotion = $derived(prefersReducedMotion.current);

  let catalog = $state<Catalog>(FALLBACK_CATALOG);

  let sourceKind = $state<SetupInput['sourceKind']>('url');
  let sourceUrl = $state('');
  let bookStructure = $state<SetupInput['bookStructure']>('auto');
  let sourceLanguage = $state('en');
  let targetLanguage = $state('en-US');
  let needsTranslation = $state(false);
  let translationTouched = $state(false);
  let computeTags = $state<string[]>(['cpu']);
  let runtimePref = $state<SetupInput['runtimePref']>('onnx');
  let priority = $state<SetupInput['priority']>('balanced');
  let notes = $state('');

  let generatedPrompt = $state<string | null>(null);
  let copyMessage = $state('');
  let copyFailed = $state(false);
  let copyTimer: number | undefined;
  let lastAnnouncement = '';

  $effect(() => {
    if (!translationTouched) {
      const targetPrefix = targetLanguage.split('-')[0];
      needsTranslation = sourceLanguage !== targetPrefix;
    }
  });

  onMount(() => {
    mounted = true;
    void loadLiveCatalog().then(({ catalog: next }) => {
      catalog = next;
    });
    return () => {
      if (copyTimer !== undefined) window.clearTimeout(copyTimer);
    };
  });

  function toggleCompute(tag: string) {
    if (computeTags.includes(tag)) {
      computeTags = computeTags.filter((t) => t !== tag);
    } else {
      computeTags = [...computeTags, tag];
    }
  }

  async function copyText(text: string) {
    if (copyTimer !== undefined) window.clearTimeout(copyTimer);
    copyFailed = false;
    try {
      await navigator.clipboard.writeText(text);
      let msg = 'Copied to clipboard — paste it into any chat AI!';
      if (msg === lastAnnouncement) msg += '\u00A0';
      lastAnnouncement = msg;
      copyMessage = msg;
    } catch {
      copyFailed = true;
      let msg = 'Could not copy automatically — open the prompt below to copy it.';
      if (msg === lastAnnouncement) msg += '\u00A0';
      lastAnnouncement = msg;
      copyMessage = msg;
    }
  }

  async function handleGenerate(event: SubmitEvent) {
    event.preventDefault();
    const prompt = buildSetupPrompt(
      {
        sourceKind,
        sourceUrl,
        bookStructure,
        sourceLanguage,
        targetLanguage,
        needsTranslation,
        computeTags,
        runtimePref,
        priority,
        notes,
      },
      catalog,
    );
    generatedPrompt = prompt;
    await copyText(prompt);
  }

  function downloadPrompt() {
    if (!generatedPrompt) return;
    const blob = new Blob([generatedPrompt], { type: 'text/markdown;charset=utf-8' });
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url;
    a.download = 'storycast-setup-prompt.md';
    a.click();
    URL.revokeObjectURL(url);
  }
</script>

<div class="flex min-h-screen flex-col bg-background">
  <!-- Header matching my-page/blog -->
  <header class="sticky top-0 z-20 w-full bg-white text-dark shadow-lg">
    <div class="mx-auto flex max-w-4xl items-center justify-between gap-4 p-2 lg:p-4">
      <div class="flex items-center gap-4">
        <div
          class="rounded-full bg-background p-1 shadow-lg transition-all duration-200 hover:scale-102 hover:brightness-102 lg:p-2"
        >
          <a href="#start" title="Storycast">
            <svg class="h-10 w-auto lg:h-14" viewBox="0 0 92.09 61.75" aria-hidden="true">
              <g fill="none" stroke-linecap="round" stroke-linejoin="round">
                <g stroke="#fff" stroke-width="9px">
                  <path
                    d="M27.7,24.17c-.56-.68-3.14-3.77-6.92-3.49-7.25.55-9.22,6.21-9.17,10.75.07,5.26,5.65,9.58,11.08,9.61,24.87.15,31.49-26.63,31.49-26.63l.45,26.29c2.71.86,16.46-26.49,16.46-26.49l.2,26.48"
                  />
                  <path
                    d="M87.59,7.61c-.51-.77-2.06-3.08-4.81-3.11-2.58-.03-5.27,2.82-5.27,4.81l-.12,47.94"
                  />
                  <path d="M4.5,47.39h83.05" />
                </g>
                <g stroke="#495d83" stroke-width="4px">
                  {#if mounted}
                    <path
                      in:draw={{
                        duration: reducedMotion ? 0 : 700,
                        easing: (t) => {
                          const mid = 0.48;
                          if (t < mid) return t;
                          const nT = (t - mid) / (1 - mid);
                          return mid + nT * nT * nT * (1 - mid);
                        },
                      }}
                      d="M27.67,23.97c-.56-.68-3.14-3.77-6.92-3.49-7.25.55-9.22,6.21-9.17,10.75.07,5.26,5.65,9.58,11.08,9.61,24.87.15,31.49-26.63,31.49-26.63l.45,26.29c2.71.86,16.46-26.49,16.46-26.49l.2,26.48"
                    />
                  {/if}
                  <path
                    d="M87.57,7.41c-.51-.77-2.06-3.08-4.81-3.11-2.58-.03-5.27,2.82-5.27,4.81l-.12,47.94"
                  />
                  <path d="M4.48,47.19h83.05" />
                </g>
              </g>
            </svg>
          </a>
        </div>

        <a
          class="text-2xl font-semibold text-dark transition-all duration-200 hover:scale-102 lg:text-3xl"
          href="#start"
        >
          Storycast
        </a>
      </div>

      <div class="duo-btn" data-duo-color="primary" data-duo-shape="round">
        <a href="https://github.com/lhuthng/storycast" class="text-sm">GitHub</a>
      </div>
    </div>
  </header>

  <main id="start" class="mx-auto w-full max-w-4xl grow space-y-4 px-3 py-5 sm:px-5">
    <!-- Friendly user intro -->
    <section class="rounded-xl bg-white p-5 text-dark drop-shadow-sm sm:p-6">
      <h1 class="text-2xl font-semibold text-dark">
        Getting started with Storycast
        <span aria-hidden="true" class="ml-1 text-base font-normal opacity-70">ヾ(＾∇＾)</span>
      </h1>
      <p class="mt-2 text-base leading-relaxed">
        Reading through all the docs just to turn one book into an audiobook is a lot — so I made
        this helper instead. Fill in a few details about your book below, and it will build and copy
        a ready-to-paste prompt for you.
      </p>
      <p class="mt-2 text-base leading-relaxed">
        Drop that prompt into any chat AI you like (ChatGPT, Gemini, Claude — free ones work fine),
        and it will check your book, pick the right settings, and help you get started fast.
      </p>
    </section>

    <!-- Main Form -->
    <section class="rounded-xl bg-white p-5 text-dark drop-shadow-sm sm:p-6">
      <form class="space-y-5" onsubmit={handleGenerate}>
        <fieldset class="space-y-2">
          <legend class="text-base font-medium text-dark">Where is your book?</legend>
          <div class="grid grid-cols-4 gap-2">
            {#each [
              { id: 'url', label: 'URL' },
              { id: 'epub', label: 'EPUB' },
              { id: 'txt', label: 'TXT' },
              { id: 'md', label: 'MD' },
            ] as opt}
              <div
                class="duo-btn"
                data-duo-color={sourceKind === opt.id ? 'dark' : 'primary'}
                data-duo-shape="round"
              >
                <button
                  type="button"
                  aria-pressed={sourceKind === opt.id}
                  onclick={() => (sourceKind = opt.id as SetupInput['sourceKind'])}
                  class="text-sm"
                >
                  {opt.label}
                </button>
              </div>
            {/each}
          </div>

          <input
            type={sourceKind === 'url' ? 'url' : 'text'}
            bind:value={sourceUrl}
            placeholder={sourceKind === 'url'
              ? 'Paste your book link here (e.g. https://...)'
              : 'Book title or how your chapters are organized'}
            class="mt-1 w-full rounded-xl border-2 border-secondary bg-white px-3.5 py-2.5 text-base text-dark placeholder:text-primary/70 focus:border-dark focus:outline-none"
          />
        </fieldset>

        <label class="block space-y-1.5">
          <span class="text-base font-medium text-dark">How is the book structured?</span>
          <select
            bind:value={bookStructure}
            class="w-full rounded-xl border-2 border-secondary bg-white px-3 py-2.5 text-base text-dark focus:border-dark focus:outline-none"
          >
            <option value="auto">Not sure — let the AI figure it out</option>
            <option value="chapters">Chapters (flat list)</option>
            <option value="volumes">Volumes &rarr; Chapters</option>
            <option value="single">Short volume / 1 file = 1 chapter</option>
          </select>
        </label>

        <div class="grid gap-4 sm:grid-cols-2">
          <label class="block space-y-1.5">
            <span class="text-base font-medium text-dark">Book language</span>
            <select
              bind:value={sourceLanguage}
              class="w-full rounded-xl border-2 border-secondary bg-white px-3 py-2.5 text-base text-dark focus:border-dark focus:outline-none"
            >
              {#each SOURCE_LANGUAGES as lang}
                <option value={lang.value}>{lang.label}</option>
              {/each}
            </select>
          </label>

          <label class="block space-y-1.5">
            <span class="text-base font-medium text-dark">Audiobook language</span>
            <select
              bind:value={targetLanguage}
              class="w-full rounded-xl border-2 border-secondary bg-white px-3 py-2.5 text-base text-dark focus:border-dark focus:outline-none"
            >
              {#each TARGET_LANGUAGES as lang}
                <option value={lang.value}>{lang.label}</option>
              {/each}
            </select>
          </label>
        </div>

        <label class="flex cursor-pointer items-center gap-3 rounded-xl bg-role-surface px-4 py-3 text-base text-dark">
          <input
            type="checkbox"
            bind:checked={needsTranslation}
            onchange={() => (translationTouched = true)}
            class="h-4 w-4 rounded"
          />
          <span>Translate the book before narrating</span>
        </label>

        <fieldset class="space-y-2">
          <legend class="text-base font-medium text-dark">What machine will you run it on?</legend>
          <div class="grid gap-2 sm:grid-cols-2">
            {#each COMPUTE_OPTIONS as opt}
              <label class="flex cursor-pointer items-center gap-2.5 rounded-xl bg-primary-20/55 px-3.5 py-2.5 text-sm text-dark">
                <input
                  type="checkbox"
                  checked={computeTags.includes(opt.id)}
                  onchange={() => toggleCompute(opt.id)}
                  class="h-4 w-4 rounded"
                />
                <span>{opt.label}</span>
              </label>
            {/each}
          </div>
        </fieldset>

        <div class="grid gap-4 sm:grid-cols-2">
          <label class="block space-y-1.5">
            <span class="text-base font-medium text-dark">Voice engine runtime</span>
            <select
              bind:value={runtimePref}
              class="w-full rounded-xl border-2 border-secondary bg-white px-3 py-2.5 text-base text-dark focus:border-dark focus:outline-none"
            >
              <option value="onnx">Local ONNX (no Python needed)</option>
              <option value="any">Anything works</option>
              <option value="python">Python is fine</option>
            </select>
          </label>

          <label class="block space-y-1.5">
            <span class="text-base font-medium text-dark">What matters more?</span>
            <select
              bind:value={priority}
              class="w-full rounded-xl border-2 border-secondary bg-white px-3 py-2.5 text-base text-dark focus:border-dark focus:outline-none"
            >
              <option value="balanced">Balanced</option>
              <option value="quality">More expressive voices</option>
              <option value="fast">Faster / lighter on RAM</option>
            </select>
          </label>
        </div>

        <label class="block space-y-1.5">
          <span class="text-base font-medium text-dark">
            Anything else about the book? <span class="font-normal text-primary">(optional)</span>
          </span>
          <textarea
            bind:value={notes}
            rows="3"
            placeholder="Genre, mood, special formatting, or paste a short paragraph if the site needs login..."
            class="w-full rounded-xl border-2 border-secondary bg-white px-3.5 py-2.5 text-base text-dark placeholder:text-primary/70 focus:border-dark focus:outline-none"
          ></textarea>
        </label>

        <div class="flex flex-wrap items-center gap-3 pt-1">
          <div class="duo-btn" data-duo-color="dark" data-duo-shape="round">
            <button type="submit" class="px-5 py-2 text-base">
              Generate &amp; copy prompt
            </button>
          </div>

          {#if copyMessage}
            <span
              role="status"
              class="text-sm font-medium text-dark"
              data-failed={copyFailed ? '' : undefined}
            >
              {copyMessage}
            </span>
          {/if}
        </div>
      </form>

      <!-- Only shown AFTER the user clicks Generate & copy -->
      {#if generatedPrompt}
        <div class="mt-6 space-y-3 rounded-xl bg-role-surface p-4">
          <div class="flex flex-wrap items-center justify-between gap-3">
            <p class="text-base font-medium text-dark">
              Your prompt is ready — paste it into ChatGPT, Gemini, or Claude.
            </p>
            <div class="flex flex-wrap items-center gap-2">
              <div class="duo-btn" data-duo-color="dark" data-duo-shape="round">
                <button
                  type="button"
                  onclick={() => generatedPrompt && copyText(generatedPrompt)}
                  class="text-sm"
                >
                  Copy again
                </button>
              </div>
              <div class="duo-btn" data-duo-color="primary" data-duo-shape="round">
                <button type="button" onclick={downloadPrompt} class="text-sm">
                  Save .md
                </button>
              </div>
            </div>
          </div>

          <details class="rounded-lg bg-white p-3">
            <summary class="cursor-pointer text-sm font-medium text-dark">
              Peek at the generated prompt
            </summary>
            <pre
              class="prompt-scroll mt-3 max-h-96 overflow-auto whitespace-pre-wrap break-words font-mono text-sm leading-relaxed text-dark"
            >{generatedPrompt}</pre>
          </details>
        </div>
      {/if}
    </section>
  </main>

  <!-- Simple footer in the same dark-bar style -->
  <footer class="mt-4 w-full bg-dark py-4 text-white">
    <div class="mx-auto flex max-w-4xl flex-wrap items-center justify-between gap-4 px-4 sm:px-5">
      <p class="text-sm text-white/90">
        Storycast &middot; hand-crafted with Svelte & Rust
        <span aria-hidden="true" class="ml-1 opacity-75">_(:3 」∠)_</span>
      </p>
      <div class="flex items-center gap-4 text-sm font-medium">
        <a href="https://huuthangle.site" class="underline-offset-4 hover:underline">
          Visit my blog
        </a>
        <a href="https://github.com/lhuthng/storycast" class="underline-offset-4 hover:underline">
          GitHub
        </a>
      </div>
    </div>
  </footer>
</div>
