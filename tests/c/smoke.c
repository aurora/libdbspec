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

    /* A profile for the detected server; it keeps the bundle alive after dbspec_specs_free. */
    DbspecProfile *profile = NULL;
    CHECK(dbspec_profile_new(specs, found.engine ? found.engine : "mariadb", found.major, found.minor,
                             found.patch, &profile) == DBSPEC_STATUS_OK);
    DbspecProfile *missing = NULL;
    CHECK(dbspec_profile_new(specs, "no-such-engine", 1, 0, 0, &missing) == DBSPEC_STATUS_NOT_FOUND);
    CHECK(missing == NULL);
    dbspec_specs_free(specs);

    DbspecSupport support = DBSPEC_SUPPORT_UNKNOWN;
    CHECK(dbspec_profile_capability(profile, "dml.returning", &support) == DBSPEC_STATUS_OK);
    CHECK(support == DBSPEC_SUPPORT_PARTIAL); /* MariaDB: no UPDATE ... RETURNING */
    printf("dml.returning %d\n", (int)support);
    CHECK(dbspec_profile_capability(profile, "no.such-capability", &support) == DBSPEC_STATUS_NOT_FOUND);
    DbspecKeyword keyword = DBSPEC_KEYWORD_UNKNOWN;
    CHECK(dbspec_profile_keyword(profile, "select", &keyword) == DBSPEC_STATUS_OK);
    CHECK(keyword == DBSPEC_KEYWORD_RESERVED);
    char *json = NULL;
    CHECK(dbspec_profile_json(profile, &json) == DBSPEC_STATUS_OK);
    CHECK(json != NULL && strstr(json, "\"engine\":\"mariadb\"") != NULL);
    dbspec_string_free(json);

    /* Splitting a script: DELIMITER is consumed, the procedure body stays one statement. */
    static const char script[] =
        "DELIMITER $$\nCREATE PROCEDURE p() BEGIN SELECT 'a;b'; END$$\nDELIMITER ;\nCALL p(); -- done\n";
    DbspecUnitList *units = NULL;
    CHECK(dbspec_profile_split(profile, script, strlen(script), &units) == DBSPEC_STATUS_OK);
    CHECK(dbspec_unit_list_len(units) == 2);
    for (size_t i = 0; i < dbspec_unit_list_len(units); i++) {
        DbspecUnit unit;
        CHECK(dbspec_unit_list_get(units, i, &unit) == DBSPEC_STATUS_OK);
        printf("unit %zu: %.*s\n", i, (int)(unit.end - unit.start), script + unit.start);
    }
    dbspec_unit_list_free(units);

    /* Tokens for highlighting; with sql_mode ANSI_QUOTES "x" is an identifier. */
    DbspecProfile *ansi = NULL;
    CHECK(dbspec_profile_with_setting(profile, "sql_mode", "STRICT_TRANS_TABLES,ANSI_QUOTES", &ansi) == DBSPEC_STATUS_OK);
    static const char query[] = "SELECT \"x\" /*!50000 , 1 */";
    DbspecTokenList *tokens = NULL;
    CHECK(dbspec_profile_tokens(ansi, query, strlen(query), &tokens) == DBSPEC_STATUS_OK);
    int identifiers = 0, executable = 0;
    for (size_t i = 0; i < dbspec_token_list_len(tokens); i++) {
        DbspecToken token;
        CHECK(dbspec_token_list_get(tokens, i, &token) == DBSPEC_STATUS_OK);
        identifiers += token.kind == DBSPEC_TOKEN_KIND_IDENTIFIER;
        executable += token.kind == DBSPEC_TOKEN_KIND_EXECUTABLE_OPEN && token.has_version && token.major == 5;
    }
    CHECK(identifiers == 1 && executable == 1);
    printf("tokens %zu\n", dbspec_token_list_len(tokens));
    dbspec_token_list_free(tokens);
    dbspec_profile_free(ansi);
    dbspec_profile_free(profile);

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
