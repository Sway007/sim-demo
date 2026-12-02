/* The single raygui implementation unit. Compiled as C because raygui and its
 * bundled style headers are C code (style_dark.h does not compile as C++). */
#include <string.h>
#define RAYGUI_IMPLEMENTATION
#include "raygui.h"
#include "dark/style_dark.h"
#include "raygui_style.h"

void SimGuiLoadDarkStyle(void) { GuiLoadStyleDark(); }
