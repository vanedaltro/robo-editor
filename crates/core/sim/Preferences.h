// Settings that outlast a restart. Solder keeps them in the project's .solder/sim folder.
#pragma once
#include <vector>

#include "Arduino.h"

typedef enum { PT_I8, PT_U8, PT_I16, PT_U16, PT_I32, PT_U32, PT_I64, PT_U64, PT_STR, PT_BLOB, PT_INVALID } PreferenceType;

class Preferences {
 public:
  ~Preferences() { end(); }
  bool begin(const char *name, bool readOnly = false, const char *partition = nullptr);
  void end() { started = false; }
  bool clear();
  bool remove(const char *key);
  bool isKey(const char *key) { return kind(key) != 0; }
  size_t freeEntries() { return 500; }
  PreferenceType getType(const char *key) {
    static const char kinds[] = "bBhHiIlLsx";
    char k = kind(key);
    return k ? (PreferenceType)(strchr(kinds, k) - kinds) : PT_INVALID;
  }

#define SOLDER_PREFERENCE(Name, Type, letter) \
  size_t put##Name(const char *key, Type v) { return put(key, letter, &v, sizeof v); } \
  Type get##Name(const char *key, Type otherwise = 0) { \
    std::vector<uint8_t> b; \
    Type v; \
    return get(key, letter, b) && b.size() == sizeof v ? memcpy(&v, b.data(), sizeof v), v : otherwise; \
  }
  SOLDER_PREFERENCE(Char, int8_t, 'b')
  SOLDER_PREFERENCE(UChar, uint8_t, 'B')
  SOLDER_PREFERENCE(Short, int16_t, 'h')
  SOLDER_PREFERENCE(UShort, uint16_t, 'H')
  SOLDER_PREFERENCE(Int, int32_t, 'i')
  SOLDER_PREFERENCE(UInt, uint32_t, 'I')
  SOLDER_PREFERENCE(Long, int32_t, 'i')
  SOLDER_PREFERENCE(ULong, uint32_t, 'I')
  SOLDER_PREFERENCE(Long64, int64_t, 'l')
  SOLDER_PREFERENCE(ULong64, uint64_t, 'L')
  SOLDER_PREFERENCE(Float, float, 'x')
  SOLDER_PREFERENCE(Double, double, 'x')
#undef SOLDER_PREFERENCE
  size_t putBool(const char *key, bool v) { return putUChar(key, v); }
  bool getBool(const char *key, bool otherwise = false) { return getUChar(key, otherwise) == 1; }

  size_t putString(const char *key, const char *v) { return put(key, 's', v, strlen(v)); }
  size_t putString(const char *key, String v) { return putString(key, v.c_str()); }
  String getString(const char *key, String otherwise = String()) {
    std::vector<uint8_t> b;
    return get(key, 's', b) ? String((const char *)b.data(), b.size()) : otherwise;
  }
  size_t getString(const char *key, char *to, size_t size) {
    std::vector<uint8_t> b;
    if (!get(key, 's', b) || b.size() + 1 > size) return 0;
    memcpy(to, b.data(), b.size()), to[b.size()] = 0;
    return b.size() + 1;
  }
  size_t putBytes(const char *key, const void *data, size_t n) { return n ? put(key, 'x', data, n) : 0; }
  size_t getBytesLength(const char *key) {
    std::vector<uint8_t> b;
    return get(key, 'x', b) ? b.size() : 0;
  }
  size_t getBytes(const char *key, void *to, size_t size) {
    std::vector<uint8_t> b;
    if (!get(key, 'x', b) || b.size() > size) return 0;
    memcpy(to, b.data(), b.size());
    return b.size();
  }

 private:
  String space;
  bool started = false, readOnly = false;
  char kind(const char *key);
  size_t put(const char *key, char kind, const void *data, size_t n);
  bool get(const char *key, char kind, std::vector<uint8_t> &to);
};
