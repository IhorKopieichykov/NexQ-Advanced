import { useAIActionsStore } from "../stores/aiActionsStore";

/** A new install shows Assist alone: for tests of the other actions' buttons and keys. */
export function showEveryAction(): void {
  const { configs } = useAIActionsStore.getState();
  useAIActionsStore.setState({
    configs: {
      ...configs,
      actions: Object.fromEntries(
        Object.entries(configs.actions).map(([mode, action]) => [mode, { ...action, visible: action.isBuiltIn && ["ActionItemsExtraction", "BookmarkSuggestions"].includes(mode) ? false : true }]),
      ),
    },
  });
}
