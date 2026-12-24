import type { PackageRegistryChangeResult, PackageRegistryPasswordParams, PackageRegistryStatusDto } from "@termloop/contract/current";

export type PackageRegistryResult<T> = Readonly<{ ok: true; value: T }> | Readonly<{ ok: false; message: string }>;

/** The passwords of private package registries: one for each host, for the
    whole server. For admins only, reading the list too. No answer holds a
    password. */
export interface PackageRegistryPort {
  list(): Promise<PackageRegistryResult<PackageRegistryStatusDto>>;
  /** The first one for its host. */
  give(password: PackageRegistryPasswordParams): Promise<PackageRegistryResult<PackageRegistryChangeResult>>;
  replace(password: PackageRegistryPasswordParams): Promise<PackageRegistryResult<PackageRegistryChangeResult>>;
  remove(host: string): Promise<PackageRegistryResult<PackageRegistryChangeResult>>;
}

/** The server's bounds. */
export const REGISTRY_PASSWORD_LIMIT = 8_192;
export const REGISTRY_USER_NAME_LIMIT = 256;
