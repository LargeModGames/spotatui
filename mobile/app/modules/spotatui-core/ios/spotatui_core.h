// The C entry of libspotatui_mobile.a; the symbols are in mobile/core/src/ios.rs.
char *spotatui_start(const char *files, const char *cache, char **error);
char *spotatui_start_with_locale(const char *files, const char *cache, const char *locale, char **error);
void spotatui_free(char *string);
