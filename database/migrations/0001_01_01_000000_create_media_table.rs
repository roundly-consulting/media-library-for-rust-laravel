//! The `media` table, column for column the PHP twin's
//! `0001_01_01_000000_create_media_table.php`.

use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("media", |table| {
            table.id();
            table.uuid("uuid").unique();

            // Polymorphic owner: null on both columns means global media. `model_id` is a string so
            // owners keyed by integer, UUID or ULID are all stored without coercion.
            table.string("model_type").nullable();
            table.string("model_id").nullable();

            table.string("bucket_name").default("default").index();
            table.string("name");
            table.string("file_name");
            table.string("mime_type").nullable();
            table.string("extension").nullable();

            table.string("disk");
            table.string("variants_disk").nullable();

            // Relative path of the stored original. On dedup it points at the canonical row's file.
            table.string("path").nullable();

            table.big_integer("size").unsigned();
            table.string("visibility").default("public");

            table.jsonb("custom_properties").nullable();
            table.jsonb("generated_variants").nullable();

            // Content hash: dedup key and integrity baseline. 128 characters holds a 512-bit digest.
            table.string("checksum").length(128).nullable();

            table.integer("width").unsigned().nullable();
            table.integer("height").unsigned().nullable();

            table.jsonb("placeholders").nullable();

            table.string("draft_token").nullable().index();
            table.timestamp("draft_expires_at").nullable();

            table.integer("order_column").unsigned().nullable().index();

            table.timestamps();
            table.soft_deletes();

            table.index(["model_type", "model_id"]);
            table.index(["disk", "visibility", "checksum"]);

            // The shared-original reference count: which rows point at a stored file.
            table.index(["disk", "path"]);
        })
        .await
}
