-- Speed up personal memory listing and recall without widening shared rows.

CREATE INDEX memories_tenant_space_user_idx
    ON memories (tenant_id, space_id, user_id)
    WHERE scope = 'user';
