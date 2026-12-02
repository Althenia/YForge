import type { QueryClient, QueryFunctionContext } from "@tanstack/solid-query";
import { client } from "../ipc/client";
import { aiKeys } from "./queryKeys";

export const refreshProviders = (queryClient: QueryClient, providerId?: string, reloadModels = true) =>
  Promise.all([
    queryClient.invalidateQueries({ queryKey: aiKeys.providers }),
    queryClient.invalidateQueries({ queryKey: aiKeys.features }),
    ...(reloadModels ? [queryClient.invalidateQueries(providerId ? { queryKey: aiKeys.models(providerId) } : { queryKey: ["ai", "models"] })] : []),
  ]);

export const providersOptions = () => ({ queryKey: aiKeys.providers, queryFn: () => client.aiProvidersList() });

export const modelsOptions = (id: string) => ({ queryKey: aiKeys.models(id), queryFn: async ({ client: queryClient }: QueryFunctionContext) => {
  try {
    return await client.aiProviderModels(id);
  } finally {
    void refreshProviders(queryClient, id, false);
  }
}, enabled: id !== "", staleTime: Infinity, retry: false });
