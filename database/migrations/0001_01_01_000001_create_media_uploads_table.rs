//! Direct-upload tickets, column for column the PHP twin's
//! `0001_01_01_000001_create_media_uploads_table.php`: one row per presigned upload, from issue
//! to adoption (or rejection, abort, expiry). No foreign key ties it to `media`.

use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("media_uploads", |table| {
            table.ulid("id").primary();

            // sha256 of the ticket's bearer secret; the secret itself is never stored.
            table.char("token_hash").length(64).unique();

            // The uuid the adopted media gets: unique, so one ticket never makes two rows.
            table.uuid("media_uuid").unique();

            table.string("disk");
            table.string("path");
            // `"0"`, not `false`: Laravel PHP quotes every default, so the column reads `'0'` there too.
            table.boolean("in_place").default("0");

            table.string("bucket_name");
            table.string("model_type").nullable();
            table.string("model_id").nullable();
            table.boolean("draft").default("0");

            table.string("actor_type").nullable();
            table.string("actor_id").nullable();

            table.string("file_name");
            table.big_integer("declared_size").unsigned().nullable();
            table.string("declared_mime").nullable();
            table.string("declared_checksum").nullable();
            table.big_integer("max_size").unsigned();
            table.string("visibility");
            table.jsonb("options").nullable();

            table.string("multipart_upload_id").length(1024).nullable();
            table.big_integer("part_size").unsigned().nullable();
            table.integer("part_count").unsigned().nullable();

            table.string("status").length(16);
            table.string("failure_reason").nullable();
            table.big_integer("media_id").unsigned().nullable().index();

            table.timestamp("expires_at");
            table.timestamp("claimed_at").nullable();
            table.timestamps();

            table.index(["status", "expires_at"]);
            table.index(["model_type", "model_id", "status"]);
        })
        .await
}
