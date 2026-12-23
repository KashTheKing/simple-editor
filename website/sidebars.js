// @ts-check
/** @type {import('@docusaurus/plugin-content-docs').SidebarsConfig} */
module.exports = {
  tutorial: [
    'getting-started',
    'macos',
    'interface',
    'screens',
    'media-player',
    {
      type: 'category',
      label: 'Editing',
      collapsed: false,
      items: ['library', 'find-a-reference', 'project-settings', 'mixing-cameras', 'screen-recording', 'streams-and-devices', 'viewer', 'social-guides', 'device-emulator', 'timeline', 'inspector', 'animator', 'effects', 'background-removal', 'masks', 'html-layers', 'chat-forum-threads', 'browser-layer', 'online-library', 'stock', 'my-gallery', 'templates', 'classic-2000s'],
    },
    {
      type: 'category',
      label: 'Finishing',
      collapsed: false,
      items: ['captions', 'color', 'audio', 'audio-visualizers', 'beat-aligner', 'music-and-discs', 'export', 'export-audio-tracks', 'faster-exports', 'handoff'],
    },
    {
      type: 'category',
      label: 'Editing with AI',
      collapsed: false,
      items: ['assistant', 'project-context', 'editing-styles', 'editing-skills', 'voice'],
    },
    {
      type: 'category',
      label: 'Reference',
      collapsed: false,
      items: ['right-click', 'shortcuts', 'advanced', 'scripting', 'plugins', 'report-a-bug'],
    },
    {
      type: 'category',
      label: 'Guides',
      collapsed: false,
      items: ['making-the-trailer'],
    },
  ],
};
