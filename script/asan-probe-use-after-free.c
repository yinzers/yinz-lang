#include <stdlib.h>
#include <stdio.h>

int main(void) {
    int *freed_cell = malloc(sizeof(int));
    *freed_cell = 7;
    free(freed_cell);
    printf("%d\n", *freed_cell);
    return 0;
}
