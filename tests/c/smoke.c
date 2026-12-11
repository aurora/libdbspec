/* SPDX-License-Identifier: MPL-2.0
 *
 * Uses the C ABI the way a C or Pascal caller does: header only, linked against the cdylib.
 * Usage: smoke <path to db-specs.json> */

#include <stdio.h>
#include <string.h>

#include "dbspec.h"

static int failures = 0;

#define CHECK(cond)                                                       \
    do {                                                                  \
        if (!(cond)) {                                                    \
            fprintf(stderr, "%s:%d: CHECK failed: %s\n", __FILE__, __LINE__, #cond); \
            failures++;                                                   \
        }                                                                 \
    } while (0)

int main(int argc, char **argv) {
    if (argc != 2) {
        fprintf(stderr, "usage: %s <db-specs.json>\n", argv[0]);
        return 2;
    }

    uint32_t abi = dbspec_abi_version();
    CHECK(abi >> 16 == DBSPEC_ABI_VERSION_MAJOR);
    CHECK((abi & 0xffff) >= DBSPEC_ABI_VERSION_MINOR);
    printf("libdbspec %s, ABI %u.%u\n", dbspec_version(), abi >> 16, abi & 0xffff);

    DbspecSpecs *specs = NULL;
    DbspecStatus status = dbspec_specs_load_file(argv[1], &specs);
    if (status != DBSPEC_STATUS_OK) {
        fprintf(stderr, "load failed (%d): %s\n", (int)status, dbspec_last_error());
        return 1;
    }
    CHECK(dbspec_last_error() == NULL);

    uint32_t format = 0;
    CHECK(dbspec_specs_format_version(specs, &format) == DBSPEC_STATUS_OK);
    printf("format_version %u\n", format);

    char *ids = NULL;
    CHECK(dbspec_specs_engine_ids_json(specs, &ids) == DBSPEC_STATUS_OK);
    CHECK(ids != NULL && ids[0] == '[');
    printf("engines %s\n", ids ? ids : "(null)");
    dbspec_string_free(ids);

    /* Detection in two steps: the library names the queries, the caller answers them. Here a MariaDB
     * server on the MySQL protocol: VERSION() and the handshake text (with the 5.5.5- prefix). */
    size_t count = 0;
    CHECK(dbspec_detection_query_count(specs, "mysql", &count) == DBSPEC_STATUS_OK);
    const char *answers[8] = {0};
    CHECK(count > 0 && count <= 8);
    for (size_t i = 0; i < count && i < 8; i++) {
        const char *query = NULL;
        CHECK(dbspec_detection_query(specs, "mysql", i, &query) == DBSPEC_STATUS_OK);
        printf("query %zu: %s\n", i, query ? query : "(handshake)");
        answers[i] = query ? "11.4.5-MariaDB-ubu2404" : "5.5.5-11.4.5-MariaDB-ubu2404";
    }
    DbspecDetected found;
    CHECK(dbspec_detect(specs, "mysql", answers, count, &found) == DBSPEC_STATUS_OK);
    CHECK(found.engine != NULL && strcmp(found.engine, "mariadb") == 0);
    CHECK(found.major == 11 && found.minor == 4 && found.patch == 5);
    if (found.engine)
        printf("detected %s %u.%u.%u\n", found.engine, found.major, found.minor, found.patch);
    CHECK(dbspec_detection_query_count(specs, "no-such-protocol", &count) == DBSPEC_STATUS_NOT_FOUND);

    dbspec_specs_free(specs);

    /* Errors: status code, message per thread, NULL handle. */
    static const char bad[] = "{\"format_version\": 999, \"engines\": {}}";
    specs = (DbspecSpecs *)1;
    status = dbspec_specs_load_bytes((const uint8_t *)bad, strlen(bad), &specs);
    CHECK(status == DBSPEC_STATUS_UNSUPPORTED_FORMAT);
    CHECK(specs == NULL);
    CHECK(dbspec_last_error() != NULL && strstr(dbspec_last_error(), "999") != NULL);
    CHECK(dbspec_specs_load_file(NULL, &specs) == DBSPEC_STATUS_INVALID_ARGUMENT);

    if (failures) {
        fprintf(stderr, "%d check(s) failed\n", failures);
        return 1;
    }
    printf("ok\n");
    return 0;
}
