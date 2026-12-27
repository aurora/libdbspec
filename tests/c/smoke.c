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
    DbspecProfile *manticore = NULL;
    CHECK(dbspec_profile_new(specs, "manticore", 13, 0, 0, &manticore) == DBSPEC_STATUS_OK);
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
    /* The unit under the cursor, and the terminator to classify again from its start (ADR-0005). */
    size_t at = 0;
    CHECK(dbspec_unit_list_find(units, strlen(script) - 3, &at) == DBSPEC_STATUS_OK && at == 1);
    DbspecUnitInfo info;
    CHECK(dbspec_unit_list_info(units, 0, &info) == DBSPEC_STATUS_OK);
    CHECK(info.complete && info.changes_setting_count == 0 && strcmp(info.terminator, "$$") == 0);
    dbspec_unit_list_free(units);

    /* An executable comment is cut at its terminators unless the caller asks for whole ones (ABI 0.11). */
    static const char wrapped[] = "/*!50003 CREATE PROCEDURE p() BEGIN SELECT 1; SELECT 2; END */; SELECT 3;";
    CHECK(dbspec_profile_split_with(profile, wrapped, strlen(wrapped), NULL, 0, &units) == DBSPEC_STATUS_OK);
    CHECK(dbspec_unit_list_len(units) == 4);
    dbspec_unit_list_free(units);
    CHECK(dbspec_profile_split_with(profile, wrapped, strlen(wrapped), NULL, DBSPEC_SPLIT_WHOLE_EXECUTABLE_COMMENTS,
                                    &units) == DBSPEC_STATUS_OK);
    CHECK(dbspec_unit_list_len(units) == 2);
    dbspec_unit_list_free(units);
    CHECK(dbspec_profile_split_with(profile, wrapped, strlen(wrapped), NULL, 0x80, &units) ==
          DBSPEC_STATUS_INVALID_ARGUMENT);
    CHECK(units == NULL);

    /* Classes for highlighting, the context rules applied: count( is a function, t a name. */
    static const char select_count[] = "SELECT count(*) FROM t";
    DbspecHighlightList *classes = NULL;
    CHECK(dbspec_profile_highlight(profile, select_count, strlen(select_count), NULL, &classes) == DBSPEC_STATUS_OK);
    CHECK(dbspec_highlight_list_len(classes) == 7);
    DbspecClassifiedToken classified;
    CHECK(dbspec_highlight_list_get(classes, 1, &classified) == DBSPEC_STATUS_OK);
    CHECK(classified.token_class == DBSPEC_TOKEN_CLASS_FUNCTION);
    printf("highlight: %.*s is %s\n", (int)(classified.end - classified.start), select_count + classified.start,
           dbspec_token_class_name(classified.token_class));
    dbspec_highlight_list_free(classes);

    /* A server error: where it is, what it is. */
    static const char typo[] = "SELECT 1 FORM t";
    DbspecServerError error = {0};
    error.code = "1064";
    error.message = "You have an error in your SQL syntax; check the manual that corresponds to your MariaDB server "
                    "version for the right syntax to use near 't' at line 1";
    DbspecErrorLocation location;
    CHECK(dbspec_profile_locate_error(profile, typo, strlen(typo), &error, &location) == DBSPEC_STATUS_OK);
    CHECK(location.located && location.start == 14 && location.end == 15);
    error.code = "1213";
    error.message = NULL;
    DbspecErrorInfo *error_info = NULL;
    DbspecErrorDetails details;
    CHECK(dbspec_profile_error_info(profile, &error, &error_info) == DBSPEC_STATUS_OK);
    CHECK(dbspec_error_info_get(error_info, &details) == DBSPEC_STATUS_OK);
    CHECK(strcmp(details.error_class, "deadlock") == 0 && details.retry == DBSPEC_RETRY_TRANSACTION);
    printf("error 1213: %s, %s\n", details.name, details.error_class);
    dbspec_error_info_free(error_info);

    /* What a statement does before it is sent. */
    static const char ddl[] = "CREATE TABLE t (a INT)";
    DbspecStatementInfoList *facts = NULL;
    DbspecStatementInfo statement;
    CHECK(dbspec_profile_classify(profile, ddl, strlen(ddl), &facts) == DBSPEC_STATUS_OK);
    CHECK(dbspec_statement_info_list_len(facts) == 1);
    CHECK(dbspec_statement_info_list_get(facts, 0, &statement) == DBSPEC_STATUS_OK);
    CHECK(statement.rows == DBSPEC_STATEMENT_ROWS_NO);
    CHECK(statement.transaction == DBSPEC_STATEMENT_TRANSACTION_IMPLICIT_COMMIT);
    printf("statement: %s\n", statement.statement_class);
    dbspec_statement_info_list_free(facts);

    /* Completion: the columns of the relation that o names. */
    static const char typing[] = "SELECT o. FROM shop.orders AS o";
    DbspecCompletion *completion = NULL;
    DbspecCompletionInfo fits;
    DbspecRelation orders;
    CHECK(dbspec_profile_complete(profile, typing, strlen(typing), 9, &completion) == DBSPEC_STATUS_OK);
    CHECK(dbspec_completion_get(completion, &fits) == DBSPEC_STATUS_OK);
    CHECK(fits.slots == DBSPEC_SLOT_COLUMN && fits.has_qualifier_relation && fits.relation_count == 1);
    CHECK(dbspec_completion_relation(completion, fits.qualifier_relation, &orders) == DBSPEC_STATUS_OK);
    printf("complete: columns of %s\n", orders.name);
    dbspec_completion_free(completion);
    DbspecFunctionList *functions = NULL;
    CHECK(dbspec_profile_functions(profile, &functions) == DBSPEC_STATUS_OK);
    CHECK(dbspec_function_list_len(functions) > 100);
    dbspec_function_list_free(functions);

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

    /* A query: placeholders in the driver's style (libmariadb: ?), values in that order. */
    DbspecQuery *columns_query = NULL;
    CHECK(dbspec_profile_query(profile, "introspection.list-columns", &columns_query) == DBSPEC_STATUS_OK);
    DbspecBoundQuery *bound = NULL;
    CHECK(dbspec_query_bind(columns_query, NULL, 0, DBSPEC_PLACEHOLDER_KIND_POSITIONAL, "?", &bound) == DBSPEC_STATUS_OK);
    CHECK(strchr(dbspec_bound_query_sql(bound), '?') != NULL && strstr(dbspec_bound_query_sql(bound), ":schema") == NULL);
    printf("list-columns takes %zu values, first :%s\n", dbspec_bound_query_param_count(bound),
           dbspec_bound_query_param_name(bound, 0));
    dbspec_bound_query_free(bound);
    CHECK(dbspec_query_transform(columns_query, NULL, 0, NULL, 0, NULL, 0, NULL) == DBSPEC_STATUS_INVALID_ARGUMENT);
    dbspec_query_free(columns_query);
    char *quoted = NULL;
    CHECK(dbspec_profile_quote_identifier(profile, "a`b", &quoted) == DBSPEC_STATUS_OK);
    CHECK(strcmp(quoted, "`a``b`") == 0);
    dbspec_string_free(quoted);

    /* An operation: statements rendered from the template, names quoted, optional parts per parameter. */
    DbspecOperation *add_column = NULL;
    CHECK(dbspec_profile_operation(profile, "ddl.add-column", &add_column) == DBSPEC_STATUS_OK);
    DbspecParam add_params[] = {
        {"table", "db.t"}, {"column", "a`b"}, {"column_definition", "INT NOT NULL"}, {"after", "id"}};
    DbspecStatementList *statements = NULL;
    CHECK(dbspec_operation_render(add_column, add_params, 4, &statements) == DBSPEC_STATUS_OK);
    CHECK(dbspec_statement_list_len(statements) == 1);
    CHECK(strcmp(dbspec_statement_list_get(statements, 0),
                 "ALTER TABLE `db`.`t` ADD COLUMN `a``b` INT NOT NULL AFTER `id`") == 0);
    printf("operation: %s\n", dbspec_statement_list_get(statements, 0));
    dbspec_statement_list_free(statements);
    statements = (DbspecStatementList *)1;
    CHECK(dbspec_operation_render(add_column, add_params, 2, &statements) == DBSPEC_STATUS_INVALID_VALUE);
    CHECK(statements == NULL); /* column_definition is required */
    dbspec_operation_free(add_column);
    DbspecOperation *validate = NULL;
    CHECK(dbspec_profile_operation(profile, "session.validate-syntax", &validate) == DBSPEC_STATUS_OK);
    DbspecOperationMethod method = DBSPEC_OPERATION_METHOD_TEMPLATE;
    CHECK(dbspec_operation_method(validate, &method) == DBSPEC_STATUS_OK);
    CHECK(method == DBSPEC_OPERATION_METHOD_PROTOCOL); /* mysql_stmt_prepare */
    dbspec_operation_free(validate);
    dbspec_profile_free(profile);

    /* Manticore has no catalog: DESCRIBE {{table}} and a transform of its raw rows. */
    DbspecQuery *describe = NULL;
    CHECK(dbspec_profile_query(manticore, "introspection.list-columns", &describe) == DBSPEC_STATUS_OK);
    DbspecParam params[] = {{"schema", "Manticore"}, {"table", "docs"}};
    CHECK(dbspec_query_bind(describe, params, 2, DBSPEC_PLACEHOLDER_KIND_POSITIONAL, "?", &bound) == DBSPEC_STATUS_OK);
    CHECK(strstr(dbspec_bound_query_sql(bound), "`docs`") != NULL);
    dbspec_bound_query_free(bound);
    const char *raw_columns[] = {"Field", "Type", "Properties"};
    const char *raw_cells[] = {"id", "bigint", "", "title", "text", "indexed stored"};
    DbspecRows *rows = NULL;
    CHECK(dbspec_query_transform(describe, params, 2, raw_columns, 3, raw_cells, 2, &rows) == DBSPEC_STATUS_OK);
    CHECK(dbspec_rows_len(rows) == 2);
    DbspecCell cell;
    CHECK(dbspec_rows_get(rows, 1, 3, &cell) == DBSPEC_STATUS_OK); /* ordinal_position */
    CHECK(cell.kind == DBSPEC_CELL_KIND_INTEGER && cell.integer == 2);
    CHECK(strcmp(dbspec_rows_column_name(rows, 3), "ordinal_position") == 0);
    printf("transformed %zu rows x %zu columns\n", dbspec_rows_len(rows), dbspec_rows_column_count(rows));
    dbspec_rows_free(rows);
    dbspec_query_free(describe);
    dbspec_profile_free(manticore);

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
