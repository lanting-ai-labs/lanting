-- Platform administrators need a read-only directory across tenants. The
-- server sets this transaction-local flag only after checking the global
-- platform_admins table. Normal tenant requests never set it, and all writes
-- remain governed by the tenant-isolation policies.

CREATE POLICY tenants_platform_admin_directory ON tenants
    FOR SELECT
    USING (current_setting('app.platform_admin_directory', true) = 'on');

CREATE POLICY spaces_platform_admin_directory ON spaces
    FOR SELECT
    USING (current_setting('app.platform_admin_directory', true) = 'on');

CREATE POLICY memberships_platform_admin_directory ON memberships
    FOR SELECT
    USING (current_setting('app.platform_admin_directory', true) = 'on');
