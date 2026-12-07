declare module 'claude-code' {
  interface PluginState {
    // The ids of the turns this session's module submitted, newest last.
    plow: { seen: Shaped<string[]> }
  }
}
