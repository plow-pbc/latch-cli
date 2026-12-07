declare module 'claude-code' {
  interface PluginState {
    // The id of the last turn this session's module took.
    plow: { last: Shaped<string | null> }
  }
}
